//! Model gateways through a real host: set up from the API (admin only, the
//! key never read back), and requests on the MCP gateway's socket reach the
//! forwarder only for a known session whose agent the gateway serves.

mod common;

use agenthost_host::api::{serve_connection, Principal};
use agenthost_host::Host;
use agenthost_proto::methods::{self as m, Capability};
use agenthost_proto::*;
use common::*;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const KEY: &str = "vck_integration_key_4242";

/// One HTTP/1.1 request on the gateway's Unix socket, as the egress proxy
/// passes an agent's request on. Returns the status and body.
async fn gateway_request(socket: &std::path::Path, path: &str) -> (u16, String) {
    let mut s = tokio::net::UnixStream::connect(socket).await.unwrap();
    let req = format!(
        "POST http://mcp.agenthost.internal{path} HTTP/1.1\r\nHost: mcp.agenthost.internal\r\nAuthorization: Bearer placeholder\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = vec![];
    tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

/// One in-process client connection (no socket), as `principal`.
struct Api {
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<String>,
    next: u64,
}

impl Api {
    async fn connect(host: &Arc<Host>, principal: Principal) -> Api {
        let (tx, in_rx) = mpsc::channel(64);
        let (out_tx, rx) = mpsc::channel(256);
        tokio::spawn(serve_connection(host.clone(), principal, in_rx, out_tx));
        let mut c = Api { tx, rx, next: 0 };
        c.call(m::HELLO, json!({"protocol_version": PROTOCOL_VERSION, "client_name": "test", "client_version": "0"})).await.unwrap();
        c
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next += 1;
        let id = json!(self.next);
        self.tx.send(Message::Request(Request::new(id.clone(), method, params)).to_json()).await.unwrap();
        loop {
            let line = tokio::time::timeout(Duration::from_secs(20), self.rx.recv()).await.unwrap().unwrap();
            if let Message::Response(r) = Message::parse(&line).unwrap() {
                if r.id == id {
                    return match r.error {
                        Some(e) => Err(e),
                        None => Ok(r.result.unwrap_or(Value::Null)),
                    };
                }
            }
        }
    }

    async fn get<T: serde::de::DeserializeOwned>(&mut self, method: &str, params: Value) -> T {
        serde_json::from_value(self.call(method, params).await.unwrap()).unwrap()
    }
}

#[tokio::test]
async fn set_list_remove_and_the_key_never_comes_back() {
    let dir = tempdir();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut c = Api::connect(&host, Principal::local()).await;
    let none: Vec<ModelGateway> = c.get(m::MODEL_GATEWAY_LIST, json!({})).await;
    assert!(none.is_empty());

    let gw: ModelGateway = c.get(m::MODEL_GATEWAY_SET, json!({"kind": "vercel", "api_key": KEY})).await;
    assert_eq!(gw.kind, ModelGatewayKind::Vercel);
    assert_eq!(gw.key_hint, "…4242");
    assert_eq!(gw.agents, vec![AgentKind::Opencode]);

    // Replacing the key keeps one entry.
    let again: ModelGateway = c.get(m::MODEL_GATEWAY_SET, json!({"kind": "vercel", "api_key": "vck_second_1111"})).await;
    assert_eq!(again.key_hint, "…1111");
    assert_eq!(again.created_at, gw.created_at);
    let list: Vec<ModelGateway> = c.get(m::MODEL_GATEWAY_LIST, json!({})).await;
    assert_eq!(list.len(), 1);

    // A phone sees it, but can't change it.
    let phone = Principal { device_id: Some("phone-1".into()), capabilities: Capability::phone(), label: "phone".into() };
    let mut p = Api::connect(&host, phone).await;
    let seen: Vec<ModelGateway> = p.get(m::MODEL_GATEWAY_LIST, json!({})).await;
    assert_eq!(seen, list);
    assert!(p.call(m::MODEL_GATEWAY_SET, json!({"kind": "vercel", "api_key": "vck_phone_0000"})).await.is_err());
    assert!(p.call(m::MODEL_GATEWAY_REMOVE, json!({"kind": "vercel"})).await.is_err());

    // Nothing a client can read holds the key.
    let info = c.call(m::HOST_INFO, json!({})).await.unwrap();
    for text in [serde_json::to_string(&list).unwrap(), info.to_string()] {
        assert!(!text.contains("vck_second") && !text.contains("vck_integration"), "{text}");
    }

    assert!(c.call(m::MODEL_GATEWAY_SET, json!({"kind": "vercel", "api_key": "two words"})).await.is_err());
    assert!(c.call(m::MODEL_GATEWAY_SET, json!({"kind": "nope", "api_key": KEY})).await.is_err());

    c.call(m::MODEL_GATEWAY_REMOVE, json!({"kind": "vercel"})).await.unwrap();
    let list: Vec<ModelGateway> = c.get(m::MODEL_GATEWAY_LIST, json!({})).await;
    assert!(list.is_empty());
    assert!(c.call(m::MODEL_GATEWAY_REMOVE, json!({"kind": "vercel"})).await.is_err());
}

#[test]
fn phones_can_see_but_not_set_a_gateway() {
    let phone = Capability::phone();
    for x in [m::MODEL_GATEWAY_SET, m::MODEL_GATEWAY_REMOVE] {
        assert!(!phone.contains(&m::required_capability(x).unwrap()), "{x}");
    }
    assert!(phone.contains(&m::required_capability(m::MODEL_GATEWAY_LIST).unwrap()));
}

/// Needs Unix sockets (CI; not inside an agenthost session's sandbox).
#[tokio::test]
async fn the_gateway_socket_forwards_only_for_a_session_it_serves() {
    let th = TestHost::start().await;
    let (c, _n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let _: ModelGateway = c
        .call(m::MODEL_GATEWAY_SET, json!({"kind": "vercel", "api_key": KEY}))
        .await
        .unwrap();
    let socket = th.host.ctx.cfg.runtime_dir.join("gw.sock");

    // No such session.
    let (status, body) = gateway_request(&socket, "/s/not-a-token/ai/vercel/v1/models").await;
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("agenthost: unknown session"), "{body}");

    // A live session whose agent the gateway doesn't serve (the fake agent).
    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, Duration::from_secs(20)).await;
    let url = th.host.ctx.gateway.get().unwrap().register_session(&sid, &ws).unwrap();
    let token = url.strip_prefix("http://mcp.agenthost.internal/s/").unwrap().strip_suffix("/mcp").unwrap();
    let (status, body) = gateway_request(&socket, &format!("/s/{token}/ai/vercel/v1/messages")).await;
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("not set up for this agent"), "{body}");
    let (status, _) = gateway_request(&socket, &format!("/s/{token}/ai/nope/v1/messages")).await;
    assert_eq!(status, 404);

    // The MCP route beside it still answers.
    let (status, body) = gateway_request(&socket, &format!("/s/{token}/mcp")).await;
    // `{}` has no id: a notification, accepted with no answer.
    assert_eq!(status, 202, "{body}");
    assert!(!body.contains(KEY));
}
