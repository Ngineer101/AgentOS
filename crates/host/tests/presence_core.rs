//! `client.presence` in process through the client API, without the host's
//! socket: who counts as being at a desktop app, and until when.

mod common;

use agenthost_host::api::{serve_connection, Principal};
use agenthost_host::Host;
use agenthost_proto::jsonrpc::codes;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

struct Client {
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<String>,
    next: u64,
}

impl Client {
    async fn local(host: &Arc<Host>) -> Client {
        let (tx, in_rx) = mpsc::channel(64);
        let (out_tx, rx) = mpsc::channel(64);
        tokio::spawn(serve_connection(host.clone(), Principal::local(), in_rx, out_tx));
        let mut c = Client { tx, rx, next: 0 };
        c.call(m::HELLO, json!({"protocol_version": PROTOCOL_VERSION, "client_name": "test", "client_version": "0"})).await.unwrap();
        c
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next += 1;
        let id = json!(self.next);
        self.tx.send(Message::Request(Request::new(id.clone(), method, params)).to_json()).await.unwrap();
        loop {
            let line = tokio::time::timeout(Duration::from_secs(20), self.rx.recv()).await.expect("the host went quiet").expect("the connection closed");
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
}

#[tokio::test]
async fn a_desktop_is_present_while_it_says_so_and_stays_connected() {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    let dir = tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let here = || host.ctx.presence.anyone();

    // Being connected is not being there.
    let mut a = Client::local(&host).await;
    let mut b = Client::local(&host).await;
    assert!(!here());
    let e = a.call(m::CLIENT_PRESENCE, json!({})).await.unwrap_err();
    assert_eq!(e.code, codes::INVALID_PARAMS);
    assert!(!here());

    a.call(m::CLIENT_PRESENCE, json!({"active": true})).await.unwrap();
    assert!(here());
    // Another desktop that is not in use doesn't speak for this one.
    b.call(m::CLIENT_PRESENCE, json!({"active": false})).await.unwrap();
    assert!(here());
    a.call(m::CLIENT_PRESENCE, json!({"active": false})).await.unwrap();
    assert!(!here());

    // A desktop that goes away without saying so stops counting.
    b.call(m::CLIENT_PRESENCE, json!({"active": true})).await.unwrap();
    assert!(here());
    drop(b);
    for _ in 0..200 {
        if !here() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!here());
}
