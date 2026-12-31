//! Gateway lazy overflow proxy: oversized connector tools (such as PostHog's
//! ~42 KB `exec` schema) stay reachable under an eager tool-schema budget via
//! `agenthost__tool_schema` and `agenthost__call_tool`.

mod common;

use agenthost_proto::methods as m;
use agenthost_proto::*;
use bytes::Bytes;
use common::*;
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const T: Duration = Duration::from_secs(20);
const TOKEN: &str = "posthog-test-token-1234";

struct BigMcp {
    url: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

async fn start_big_mcp() -> BigMcp {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://127.0.0.1:{}/mcp",
        listener.local_addr().unwrap().port()
    );
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(vec![]));
    let c = calls.clone();
    tokio::spawn(async move {
        let huge_command_desc = format!(
            "CLI-style command string. Supported commands: help, tools, search, info, call.\n{}",
            "documentation-and-examples ".repeat(1500)
        );
        let huge_write_desc = format!("Mutating mega tool.\n{}", "details ".repeat(2000));
        loop {
            let Ok((s, _)) = listener.accept().await else {
                break;
            };
            let c = c.clone();
            let huge_command_desc = huge_command_desc.clone();
            let huge_write_desc = huge_write_desc.clone();
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
                    let c = c.clone();
                    let huge_command_desc = huge_command_desc.clone();
                    let huge_write_desc = huge_write_desc.clone();
                    async move {
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        let msg: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                        let Some(id) = msg.get("id").cloned().filter(|v| !v.is_null()) else {
                            return Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(hyper::StatusCode::ACCEPTED)
                                    .body(Full::new(Bytes::new()))
                                    .unwrap(),
                            );
                        };
                        let result = match msg["method"].as_str().unwrap_or("") {
                            "initialize" => json!({
                                "protocolVersion": "2025-06-18",
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "big-mcp", "version": "1"}
                            }),
                            "tools/list" => json!({"tools": [
                                {
                                    "name": "ping",
                                    "description": "Small health check",
                                    "inputSchema": {"type": "object", "properties": {}},
                                    "annotations": {"readOnlyHint": true}
                                },
                                {
                                    "name": "exec",
                                    "description": "Run PostHog CLI-style commands",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": {
                                            "command": {
                                                "type": "string",
                                                "description": huge_command_desc
                                            }
                                        },
                                        "required": ["command"]
                                    },
                                    "annotations": {"readOnlyHint": true}
                                },
                                {
                                    "name": "mutate_big",
                                    "description": "Oversized write tool",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": {
                                            "payload": {
                                                "type": "string",
                                                "description": huge_write_desc
                                            }
                                        },
                                        "required": ["payload"]
                                    }
                                }
                            ]}),
                            "tools/call" => {
                                let name = msg["params"]["name"].as_str().unwrap_or("").to_string();
                                let args = msg["params"]["arguments"].clone();
                                c.lock().unwrap().push((name.clone(), args.clone()));
                                let text = match name.as_str() {
                                    "exec" => format!("exec ok: {}", args["command"].as_str().unwrap_or("")),
                                    "mutate_big" => format!("mutated: {}", args["payload"].as_str().unwrap_or("")),
                                    "ping" => "pong".into(),
                                    _ => "unknown".into(),
                                };
                                json!({"content": [{"type": "text", "text": text}]})
                            }
                            _ => json!({}),
                        };
                        Ok(Response::builder()
                            .header("content-type", "application/json")
                            .header("mcp-session-id", "big-session")
                            .body(Full::new(Bytes::from(
                                json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
                            )))
                            .unwrap())
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(s), svc)
                    .await;
            });
        }
    });
    BigMcp { url, calls }
}

fn mcp_result_json(events: &[Event]) -> Value {
    let text = events
        .iter()
        .find(|e| e.kind == EventType::AgentMessage)
        .expect("agent message")
        .payload["text"]
        .as_str()
        .unwrap();
    let json_str = text.strip_prefix("mcp result: ").expect(text);
    let parsed: Value = serde_json::from_str(json_str).expect(json_str);
    match parsed {
        Value::String(inner) => serde_json::from_str(&inner).expect(&inner),
        other => other,
    }
}

#[tokio::test]
async fn oversized_tools_are_deferred_and_callable_with_full_policy_enforcement() {
    let server = start_big_mcp().await;
    let th = TestHost::start_with(|cfg| {
        cfg.mcp_tool_budget_override = Some(44 * 1024);
    })
    .await;
    let (c, mut n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let conn: Connector = c
        .call(
            m::CONNECTOR_ADD,
            json!({"url": server.url, "name": "PostHog", "auth": "bearer", "token": TOKEN}),
        )
        .await
        .unwrap();
    assert_eq!(conn.status, "ok", "{:?}", conn.status_detail);
    c.call::<Workspace>(
        m::WORKSPACE_UPDATE,
        json!({"workspace_id": ws, "connectors": [conn.connector_id]}),
    )
    .await
    .unwrap();

    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, T).await;
    c.subscribe(&sid, 0).await.unwrap();

    // 1. tools/list keeps builtins and small tools direct, defers the ~40 KB exec tool.
    c.prompt(&sid, "mcp-list").await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let listed = mcp_result_json(&ev);
    let tools = listed["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();

    assert!(names.contains(&"agenthost__git_fetch"), "{names:?}");
    assert!(names.contains(&"posthog__ping"), "{names:?}");
    assert!(names.contains(&"agenthost__tool_schema"), "{names:?}");
    assert!(names.contains(&"agenthost__call_tool"), "{names:?}");
    assert!(!names.contains(&"posthog__exec"), "oversized tool should be deferred: {names:?}");

    let call_def = tools.iter().find(|t| t["name"] == "agenthost__call_tool").unwrap();
    let call_desc = call_def["description"].as_str().unwrap();
    assert!(call_desc.contains("posthog__exec"), "{call_desc}");

    // 2. agenthost__tool_schema (no args) lists enabled connector tools.
    c.prompt(&sid, "mcp agenthost__tool_schema {}").await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let res = mcp_result_json(&ev);
    let txt = res["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("posthog__exec") && txt.contains("posthog__mutate_big"), "{txt}");

    // 3. agenthost__tool_schema returns the full untrimmed 40 KB schema on demand.
    c.prompt(&sid, r#"mcp agenthost__tool_schema {"name":"posthog__exec"}"#)
        .await
        .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let res = mcp_result_json(&ev);
    let txt = res["content"][0]["text"].as_str().unwrap();
    assert!(txt.len() > 35_000, "expected full schema, got {} bytes", txt.len());
    assert!(txt.contains("CLI-style command string"), "{txt}");

    // 4. Calling a deferred Read tool via agenthost__call_tool runs without approval
    //    and records a native connector ToolCall / ToolResult without duplicates.
    c.prompt(
        &sid,
        r#"mcp agenthost__call_tool {"name":"posthog__exec","arguments":{"command":"tools"}}"#,
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(!ev.iter().any(|e| e.kind == EventType::ApprovalRequested));
    let tc = ev.iter().find(|e| e.kind == EventType::ToolCall).expect("tool.call");
    assert_eq!(tc.payload["name"], "exec");
    assert_eq!(tc.payload["exposed_name"], "posthog__exec");
    assert_eq!(tc.payload["connector_name"], "PostHog");
    assert_eq!(ev.iter().filter(|e| e.kind == EventType::ToolCall).count(), 1);
    let tr = ev.iter().find(|e| e.kind == EventType::ToolResult).expect("tool.result");
    assert_eq!(tr.payload["status"], "completed");
    assert_eq!(tr.payload["output"], "exec ok: tools");

    // 5. Calling a deferred Write tool via agenthost__call_tool still enforces approval.
    c.prompt(
        &sid,
        r#"mcp agenthost__call_tool {"name":"posthog__mutate_big","arguments":{"payload":"v1"}}"#,
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, |e| e.kind == EventType::ApprovalRequested).await;
    let req = ev.last().unwrap();
    assert_eq!(req.payload["tool"], "mutate_big");
    assert_eq!(req.payload["arguments"]["payload"], "v1");
    assert_eq!(server.calls.lock().unwrap().len(), 1, "write ran before approval");

    c.request(
        m::APPROVAL_RESPOND,
        json!({"approval_id": req.payload["approval_id"], "decision": "approve"}),
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(ev
        .iter()
        .any(|e| e.kind == EventType::ToolResult && e.payload["output"] == "mutated: v1"));
    assert_eq!(server.calls.lock().unwrap().len(), 2);

    // 6. Calling a built-in via agenthost__call_tool is rejected.
    c.prompt(
        &sid,
        r#"mcp agenthost__call_tool {"name":"agenthost__git_fetch","arguments":{}}"#,
    )
    .await
    .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let res = mcp_result_json(&ev);
    assert_eq!(res["isError"], true);

    // 7. Disabling a tool hides it from both agenthost__tool_schema and agenthost__call_tool.
    c.request(
        m::CONNECTOR_UPDATE,
        json!({"connector_id": conn.connector_id, "tool_policies": {"exec": "disabled"}}),
    )
    .await
    .unwrap();
    c.prompt(&sid, r#"mcp agenthost__tool_schema {"name":"posthog__exec"}"#)
        .await
        .unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let res = mcp_result_json(&ev);
    assert_eq!(res["isError"], true);
}

#[tokio::test]
async fn non_budgeted_agents_receive_all_tools_directly() {
    let server = start_big_mcp().await;
    let th = TestHost::start().await;
    let (c, mut n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let conn: Connector = c
        .call(
            m::CONNECTOR_ADD,
            json!({"url": server.url, "name": "PostHog", "auth": "bearer", "token": TOKEN}),
        )
        .await
        .unwrap();
    c.call::<Workspace>(
        m::WORKSPACE_UPDATE,
        json!({"workspace_id": ws, "connectors": [conn.connector_id]}),
    )
    .await
    .unwrap();

    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, T).await;
    c.subscribe(&sid, 0).await.unwrap();

    c.prompt(&sid, "mcp-list").await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    let listed = mcp_result_json(&ev);
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();

    assert!(names.contains(&"posthog__exec"), "{names:?}");
    assert!(names.contains(&"posthog__mutate_big"), "{names:?}");
    assert!(!names.contains(&"agenthost__tool_schema"), "{names:?}");
    assert!(!names.contains(&"agenthost__call_tool"), "{names:?}");
}
