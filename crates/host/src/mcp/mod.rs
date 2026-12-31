//! MCP gateway.
//!
//! Agents get exactly one MCP server: this gateway, at
//! `http://mcp.agenthost.internal/s/<session token>/mcp`, a name only the
//! session's egress proxy routes (to the gateway's Unix socket). The gateway
//! holds every connector credential, lists the tools of the connectors
//! enabled for the session's workspace, applies tool policy (read: auto,
//! write: ask, by default), holds `ask` calls for approval from any paired
//! device, and forwards allowed calls to the remote server with the real
//! credential attached. Agents never see a credential.

use crate::api::Principal;
use crate::bus::BusMsg;
use crate::ctx::{Ctx, GatewayApi};
use crate::host::ConnectorAdmin;
use crate::proxy::GATEWAY_HOST;
use crate::secrets::SecretStore;
use crate::session::SessionManager;
use crate::store::{ConnectorRow, RawTool};
use crate::util::{new_id, now_ms, random_hex, truncate};
use agenthost_proto::jsonrpc::{codes, RpcError};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use anyhow::{anyhow, bail, Context as _, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::{Request, Response, StatusCode};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::net::UnixListener;
use tokio::sync::oneshot;

mod admin;
mod approvals;
mod automation_tools;
mod browser_tools;
mod builtin_tools;
mod decision_tools;
mod file_tools;
mod memory_tools;
mod oauth;
mod overflow_tools;
mod refresh;
mod remote_client;
mod server;
/// The integration tests' remote MCP server, for tests in this module too.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../tests/common/mcp_server.rs"]
mod test_mcp_server;

pub use approvals::{RUN_EVERYTHING_CONFIRMED_KEY, STILL_ASK_KEY};
pub use decision_tools::ASK_DECISION_TOOL;
pub use file_tools::SEND_FILE_TOOL;
pub use memory_tools::{MEMORY_READ_TOOL, MEMORY_SEARCH_TOOL, MEMORY_TOOL_PREFIX, MEMORY_WRITE_TOOL};
pub use overflow_tools::{deferral_policy, CALL_TOOL_TOOL, DEFERRAL_POLICY_KEY, TOOL_SCHEMA_TOOL};
pub use remote_client::NeedsSignIn;

use approvals::{marked, Asked, Pending};
use browser_tools::browser_tool_defs;
use decision_tools::PendingDecision;
use remote_client::RemoteSession;

/// How long an `ask` call waits before it is denied.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(600);
/// Results larger than this are truncated before they reach the agent.
pub const RESULT_LIMIT: usize = 256 * 1024;
/// Calls per session per minute.
pub const RATE_LIMIT: usize = 120;
const MCP_PROTOCOL: &str = "2025-06-18";

/// The host's own tool: install a command-line tool on the user's computer
/// (outside the sandbox), always after the user approves.
pub const INSTALL_TOOL: &str = "agenthost__install_tool";
/// Push a branch with the user's git credentials, after they approve.
pub const GIT_PUSH_TOOL: &str = "agenthost__git_push";
/// Fetch with the user's git credentials (changes nothing on the remote).
pub const GIT_FETCH_TOOL: &str = "agenthost__git_fetch";
/// Open a pull request with the user's GitHub CLI, after they approve.
pub const PR_TOOL: &str = "agenthost__create_pull_request";
/// Run any command-line program as the user, outside the sandbox, after
/// they approve (or a prefix they let run without asking).
pub const RUN_COMMAND_TOOL: &str = "agenthost__run_command";
/// The `tool` of an approval to reach a host the session may not (its
/// arguments are `{host, port}`), asked by the session's egress proxy.
pub const NETWORK_APPROVAL: &str = "network";
/// The browser tools (`agenthost__browser_navigate`, …): the workspace's
/// browser, signed in as the user. A session asks once, then uses them freely.
pub const BROWSER_TOOL_PREFIX: &str = "agenthost__browser_";

struct SessionReg {
    session_id: String,
    workspace_id: String,
    calls: VecDeque<Instant>,
}

pub struct Gateway {
    ctx: Arc<Ctx>,
    secrets: Arc<dyn SecretStore>,
    sessions: Weak<SessionManager>,
    socket: PathBuf,
    regs: Mutex<HashMap<String, SessionReg>>,
    approvals: Mutex<HashMap<String, Pending>>,
    decisions: Mutex<HashMap<String, PendingDecision>>,
    waiting: Mutex<HashMap<String, usize>>,
    remotes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<RemoteSession>>>>,
    http: reqwest::Client,
    /// OAuth flows waiting for their browser redirect.
    oauth: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    /// One install at a time: package managers don't like running concurrently.
    install_lock: tokio::sync::Mutex<()>,
    /// Tool prefixes connectors had before a rename (old slug → connector
    /// id): live sessions listed the tools under the old name and keep
    /// calling them so.
    renamed: Mutex<HashMap<String, String>>,
    browsers: Arc<crate::browser::Browsers>,
    /// Sessions the user let use the browser.
    browser_ok: Mutex<std::collections::HashSet<String>>,
    /// When a dropped session last asked for each connector's tools to be
    /// fetched again (ms).
    refresh_asked: Mutex<HashMap<String, i64>>,
    /// Connectors whose tools should be fetched again soon (see [`refresh`]).
    refresh_tx: tokio::sync::mpsc::UnboundedSender<String>,
    /// One OAuth token refresh per connector at a time: refresh tokens are
    /// often single-use, so two at once can leave the connector signed out.
    token_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Set once the host has both: for `agenthost__create_automation`.
    automations: std::sync::OnceLock<Arc<crate::automations::Automations>>,
}

fn secret_name(connector_id: &str, kind: &str) -> String {
    format!("mcp-{kind}-{connector_id}")
}

/// Tool name as agents see it: `<connector slug>__<tool>`.
pub fn exposed_name(slug: &str, tool: &str) -> String {
    format!("{slug}__{tool}")
}

pub fn slug(name: &str) -> String {
    agenthost_proto::connector_slug(name)
}

fn text_result(text: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

/// Classify a tool: read only when the server marks it read-only.
pub fn classify(tool: &Value) -> ToolKind {
    if tool["annotations"]["readOnlyHint"].as_bool() == Some(true) {
        ToolKind::Read
    } else {
        ToolKind::Write
    }
}

impl Gateway {
    /// Let agents ask for automations (`agenthost__create_automation`).
    pub fn set_automations(&self, a: Arc<crate::automations::Automations>) {
        let _ = self.automations.set(a);
    }

    /// Exact schemas of the host's built-in tools (including memory tools) for
    /// token/byte accounting in `usage.get`.
    pub fn builtin_tool_defs_for_usage(&self) -> Vec<Value> {
        let mut tools = self.builtin_tools();
        tools.extend(memory_tools::memory_tool_defs());
        tools
    }
}

/// Fallback built-in tool definitions for usage estimation when the gateway is
/// not started (e.g. unit tests or offline inspection).
pub fn default_builtin_tool_defs(include_browser: bool, include_memory: bool) -> Vec<Value> {
    builtin_tools::default_builtin_tool_defs(include_browser, include_memory)
}

impl GatewayApi for Gateway {
    fn ask_network<'a>(
        &'a self,
        session_id: &'a str,
        host: &'a str,
        port: u16,
    ) -> futures::future::BoxFuture<'a, crate::proxy::Asked> {
        Box::pin(async move {
            let shown = json!({"host": host, "port": port});
            let summary = if port == 443 {
                format!("Reach {host} from the sandbox")
            } else {
                format!("Reach {host} on port {port} from the sandbox")
            };
            let (decision, timed_out) = self
                .await_approval_by(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", NETWORK_APPROVAL, &shown, Some(summary))
                .await;
            match decision {
                ApprovalDecision::Approve => crate::proxy::Asked::Allowed,
                ApprovalDecision::Deny if timed_out => crate::proxy::Asked::Unanswered,
                ApprovalDecision::Deny => crate::proxy::Asked::Denied,
            }
        })
    }

    fn register_session(&self, session_id: &str, workspace_id: &str) -> Option<String> {
        let token = random_hex(24);
        let mut regs = self.regs.lock().unwrap();
        regs.retain(|_, r| r.session_id != session_id);
        regs.insert(
            token.clone(),
            SessionReg {
                session_id: session_id.into(),
                workspace_id: workspace_id.into(),
                calls: VecDeque::new(),
            },
        );
        Some(format!("http://{GATEWAY_HOST}/s/{token}/mcp"))
    }

    fn unregister_session(&self, session_id: &str) {
        self.regs
            .lock()
            .unwrap()
            .retain(|_, r| r.session_id != session_id);
        self.browsers.discard_recording(session_id);
        // Deny anything still waiting for this session.
        let ids: Vec<String> = self
            .approvals
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| p.info.session_id == session_id)
            .map(|(k, _)| k.clone())
            .collect();
        for id in ids {
            if let Some(p) = self.approvals.lock().unwrap().remove(&id) {
                let _ = p.tx.send((ApprovalDecision::Deny, "session ended".into()));
            }
        }
        self.drop_session_decisions(session_id);
    }

    fn socket_path(&self) -> PathBuf {
        self.socket.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::oauth::auth_param;
    use super::*;

    #[test]
    fn reads_parameters_from_a_bearer_challenge() {
        let h = r#"Bearer realm="OAuth", error="invalid_token", resource_metadata="https://x.dev/.well-known/oauth-protected-resource/mcp", scope="read write""#;
        assert_eq!(auth_param(h, "resource_metadata").as_deref(), Some("https://x.dev/.well-known/oauth-protected-resource/mcp"));
        assert_eq!(auth_param(h, "scope").as_deref(), Some("read write"));
        assert_eq!(auth_param(h, "realm").as_deref(), Some("OAuth"));
        // A name inside another name doesn't count.
        assert_eq!(auth_param(r#"Bearer xscope="nope""#, "scope"), None);
        assert_eq!(auth_param("Bearer scope=bare, realm=x", "scope").as_deref(), Some("bare"));
        assert_eq!(auth_param(r#"Bearer scope="""#, "scope"), None);
        assert_eq!(auth_param("", "scope"), None);
    }

    #[test]
    fn slugs_and_classification() {
        assert_eq!(slug("GitHub Issues!"), "github_issues");
        assert_eq!(slug("--"), "mcp");
        assert_eq!(exposed_name("gh", "create_issue"), "gh__create_issue");
        assert_eq!(
            classify(&json!({"annotations": {"readOnlyHint": true}})),
            ToolKind::Read
        );
        assert_eq!(
            classify(&json!({"annotations": {"readOnlyHint": false}})),
            ToolKind::Write
        );
        assert_eq!(classify(&json!({})), ToolKind::Write);
    }

    #[tokio::test]
    async fn slow_connector_initialize_does_not_block_other_connectors() {
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        use hyper_util::rt::TokioIo;

        async fn serve_mcp(delay: Duration) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((tcp, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let svc = service_fn(move |req: hyper::Request<hyper::body::Incoming>| async move {
                            let bytes = req.into_body().collect().await.unwrap().to_bytes();
                            let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                            if v["method"] == "initialize" && !delay.is_zero() {
                                tokio::time::sleep(delay).await;
                            }
                            let body = if v["method"] == "notifications/initialized" {
                                String::new()
                            } else {
                                json!({"jsonrpc":"2.0","id":v["id"],"result":{"ok":true}}).to_string()
                            };
                            Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            )
                        });
                        let _ = http1::Builder::new().serve_connection(TokioIo::new(tcp), svc).await;
                    });
                }
            });
            format!("http://{addr}/mcp")
        }

        let slow_url = serve_mcp(Duration::from_millis(600)).await;
        let fast_url = serve_mcp(Duration::ZERO).await;

        let dir = tempfile::tempdir().unwrap();
        let host = crate::Host::open(crate::HostConfig::in_dir(dir.path())).unwrap();
        let gw = Arc::new(Gateway {
            ctx: host.ctx.clone(),
            secrets: host.secrets.clone(),
            sessions: Arc::downgrade(&host.sessions),
            socket: dir.path().join("gw.sock"),
            regs: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            decisions: Mutex::new(HashMap::new()),
            waiting: Mutex::new(HashMap::new()),
            remotes: Mutex::new(HashMap::new()),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap(),
            oauth: Mutex::new(HashMap::new()),
            install_lock: tokio::sync::Mutex::new(()),
            renamed: Mutex::new(HashMap::new()),
            browsers: host.browsers.clone(),
            browser_ok: Mutex::new(Default::default()),
            refresh_asked: Mutex::new(HashMap::new()),
            refresh_tx: tokio::sync::mpsc::unbounded_channel().0,
            token_locks: Mutex::new(HashMap::new()),
            automations: Default::default(),
        });

        let mk = |id: &str, url: String| ConnectorRow {
            connector_id: id.into(),
            name: id.into(),
            url,
            auth: ConnectorAuth::None,
            enabled: true,
            read_policy: ToolPolicy::Auto,
            write_policy: ToolPolicy::Ask,
            delivery_mode: McpDeliveryMode::Auto,
            status: "ok".into(),
            status_detail: None,
            icon: None,
            oauth_meta: None,
            tools: vec![],
            created_at: 0,
        };
        let slow = mk("con_slow", slow_url);
        let fast = mk("con_fast", fast_url);

        let gw_slow = gw.clone();
        let slow_task = tokio::spawn(async move { gw_slow.remote_call(&slow, "ping", json!({})).await });
        // Give the slow initialize a moment to enter its per-connector lock.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let t0 = Instant::now();
        let fast_res = gw.remote_call(&fast, "ping", json!({})).await.unwrap();
        assert_eq!(fast_res["ok"], json!(true));
        assert!(
            t0.elapsed() < Duration::from_millis(300),
            "fast connector stalled behind slow connector ({:?})",
            t0.elapsed()
        );
        assert_eq!(slow_task.await.unwrap().unwrap()["ok"], json!(true));
    }
    /// A gateway that isn't listening, with a workspace and a session.
    fn quiet_gateway(dir: &std::path::Path) -> (Arc<crate::Host>, Arc<Gateway>, String) {
        let mut cfg = crate::HostConfig::in_dir(dir);
        cfg.enable_fake_agent = true;
        let host = crate::Host::open(cfg).unwrap();
        let gw = Arc::new(Gateway {
            ctx: host.ctx.clone(),
            secrets: host.secrets.clone(),
            sessions: Arc::downgrade(&host.sessions),
            socket: dir.join("gw.sock"),
            regs: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            decisions: Mutex::new(HashMap::new()),
            waiting: Mutex::new(HashMap::new()),
            remotes: Mutex::new(HashMap::new()),
            http: reqwest::Client::new(),
            oauth: Mutex::new(HashMap::new()),
            install_lock: tokio::sync::Mutex::new(()),
            renamed: Mutex::new(HashMap::new()),
            browsers: host.browsers.clone(),
            browser_ok: Mutex::new(Default::default()),
            refresh_asked: Mutex::new(HashMap::new()),
            refresh_tx: tokio::sync::mpsc::unbounded_channel().0,
            token_locks: Mutex::new(HashMap::new()),
            automations: Default::default(),
        });
        gw.set_automations(host.automations.clone());
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        host.ctx
            .store
            .workspace_insert(&Workspace {
                workspace_id: "ws_1".into(),
                name: "work".into(),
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
        let session = Session {
            session_id: "ses_1".into(),
            workspace_id: "ws_1".into(),
            agent: AgentKind::Fake,
            profile_id: None,
            archived_at: None,
            worktree: None,
            config_options: vec![],
            side_questions: false,
            commands: vec![],
            pull_request: None,
            pinned_at: None,
            queue_paused: false,
            allowed_hosts: vec![],
            forked_from: None,
            approval_mode: ApprovalMode::RunEverything,
            automation_id: None,
            state: SessionState::Idle,
            state_reason: None,
            acp_session_id: None,
            title: None,
            created_at: 0,
            updated_at: 0,
            last_seq: 0,
        };
        host.ctx.store.session_insert(&session).unwrap();
        gw.register_session("ses_1", "ws_1");
        (host, gw, "ses_1".into())
    }

    /// The approval a call is waiting on, once it asks.
    async fn asked(gw: &Arc<Gateway>) -> PendingApproval {
        for _ in 0..400 {
            if let Some(p) = gw.pending().pop() {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("nothing was asked");
    }

    #[tokio::test]
    async fn an_agent_sets_up_an_automation_only_with_the_users_yes() {
        let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
        let dir = tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap();
        let (host, gw, sid) = quiet_gateway(dir.path());
        assert!(gw.builtin_tools().iter().any(|t| t["name"] == automation_tools::CREATE_AUTOMATION_TOOL));
        let phone = Principal {
            device_id: Some("dev_1".into()),
            capabilities: vec![m::Capability::Read, m::Capability::Sessions, m::Capability::Approvals],
            label: "phone".into(),
        };
        let call = |args: Value| {
            let (gw, sid) = (gw.clone(), sid.clone());
            tokio::spawn(async move { gw.call_tool(&sid, "ws_1", automation_tools::CREATE_AUTOMATION_TOOL, args).await })
        };
        let text = |v: &Value| v["content"][0]["text"].as_str().unwrap_or_default().to_string();

        // What can't work is refused before anyone is asked.
        let bad = call(json!({"name": "Nightly", "prompt": "Tidy up.", "schedule": "every night", "reason": "r"})).await.unwrap();
        assert_eq!(bad["isError"], true, "{bad}");
        assert!(gw.pending().is_empty() && host.automations.list().unwrap().is_empty());

        // A plain schedule: asked even in Run everything, shown in words; a phone may agree.
        let task = call(json!({"name": "Nightly tidy", "prompt": "Tidy up.", "schedule": "0 3 * * *", "reason": "Keeps the repository tidy."}));
        let p = asked(&gw).await;
        assert_eq!((p.tool.as_str(), p.summary.as_deref()), ("create_automation", Some("Create the automation \u{201c}Nightly tidy\u{201d}")));
        let a = &p.arguments;
        assert_eq!((a["desktop_only"].as_bool(), a["command"].as_str(), a["approve_label"].as_str()), (Some(false), Some(""), Some("Create Automation")));
        let details = a["details"].as_str().unwrap();
        assert!(details.starts_with("When: Every day at 03:00 (0 3 * * *)\nStarts a session every time.\nAgent: "), "{details}");
        assert!(details.ends_with("Each run is asked:\nTidy up."), "{details}");
        assert!(host.automations.list().unwrap().is_empty(), "nothing is saved before the answer");
        gw.respond(&ApprovalRespondParams { approval_id: p.approval_id, decision: ApprovalDecision::Approve }, &phone).unwrap();
        let out = task.await.unwrap();
        assert_eq!(out["isError"], false, "{out}");
        let made = host.automations.list().unwrap();
        assert_eq!(made.len(), 1);
        assert_eq!((made[0].name.as_str(), made[0].workspace_id.as_str(), made[0].agent, made[0].enabled), ("Nightly tidy", "ws_1", AgentKind::Fake, true));
        assert!(text(&out).contains(&made[0].automation_id), "{out}");

        // With a check (or pre-approved tools) it outlives the session with the
        // user's logins: a phone can say no, but only the desktop can say yes.
        let ci = json!({
            "name": "Fix failing CI", "prompt": "CI failed: {{check.output}}", "schedule": "*/5 * * * *",
            "check": "gh run list --limit 1 --json conclusion --jq '.[] | select(.conclusion==\"failure\")'",
            "auto_approve": ["git_push"], "reason": "Looks every five minutes, costs nothing while CI is green."
        });
        let task = call(ci.clone());
        let p = asked(&gw).await;
        let a = &p.arguments;
        assert_eq!(a["desktop_only"], true);
        assert_eq!(a["command"], ci["check"]);
        assert!(a["details"].as_str().unwrap().contains("Without asking, its runs may: push its own branch"), "{a}");
        assert!(a["note"].as_str().unwrap().contains("only be approved on the desktop"));
        let yes = ApprovalRespondParams { approval_id: p.approval_id.clone(), decision: ApprovalDecision::Approve };
        assert_eq!(gw.respond(&yes, &phone).unwrap_err().code, codes::CAPABILITY_DENIED);
        assert_eq!(gw.pending().len(), 1, "still waiting for the desktop");
        gw.respond(&yes, &Principal::local()).unwrap();
        assert_eq!(task.await.unwrap()["isError"], false);
        let made = host.automations.list().unwrap();
        let c = made[1].check.clone().unwrap();
        assert_eq!((c.command.as_str(), c.timeout_seconds, c.only_when_changed), (ci["check"].as_str().unwrap(), DEFAULT_CHECK_SECONDS, true));
        assert_eq!(made[1].auto_approve, vec!["git_push"]);

        // Denied (a phone may): nothing is made.
        let task = call(ci);
        let p = asked(&gw).await;
        gw.respond(&ApprovalRespondParams { approval_id: p.approval_id, decision: ApprovalDecision::Deny }, &phone).unwrap();
        assert_eq!(task.await.unwrap()["isError"], true);
        assert_eq!(host.automations.list().unwrap().len(), 2);

        // A run of an automation can't set up more.
        host.ctx.store.session_set_automation(&sid, &made[0].automation_id).unwrap();
        let out = call(json!({"name": "More", "prompt": "x", "reason": "r"})).await.unwrap();
        assert_eq!(out["isError"], true);
        assert!(gw.pending().is_empty() && host.automations.list().unwrap().len() == 2);
        let log = host.ctx.store.events_after(&sid, 0, 100).unwrap();
        assert!(log.iter().any(|e| e.kind == EventType::ToolResult && e.payload["name"] == "create_automation" && e.payload["status"] == "completed"));
    }

    #[tokio::test]
    async fn connectors_require_explicit_workspace_opt_in_while_approved_skills_default_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = crate::HostConfig::in_dir(dir.path());
        cfg.home_dir = dir.path().join("home");
        std::fs::create_dir_all(&cfg.home_dir).unwrap();
        cfg.enable_fake_agent = true;
        let host = crate::Host::open(cfg).unwrap();
        let gw = Arc::new(Gateway {
            ctx: host.ctx.clone(),
            secrets: host.secrets.clone(),
            sessions: Arc::downgrade(&host.sessions),
            socket: dir.path().join("gw.sock"),
            regs: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            decisions: Mutex::new(HashMap::new()),
            waiting: Mutex::new(HashMap::new()),
            remotes: Mutex::new(HashMap::new()),
            http: reqwest::Client::new(),
            oauth: Mutex::new(HashMap::new()),
            install_lock: tokio::sync::Mutex::new(()),
            renamed: Mutex::new(HashMap::new()),
            browsers: host.browsers.clone(),
            browser_ok: Mutex::new(Default::default()),
            refresh_asked: Mutex::new(HashMap::new()),
            refresh_tx: tokio::sync::mpsc::unbounded_channel().0,
            token_locks: Mutex::new(HashMap::new()),
            automations: Default::default(),
        });
        let existing = dir.path().join("existing");
        std::fs::create_dir_all(&existing).unwrap();
        host.ctx
            .store
            .workspace_insert(&Workspace {
                workspace_id: "ws_1".into(),
                name: "existing".into(),
                path: existing.display().to_string(),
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

        // Start a minimal loopback MCP server exposing one read tool.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}/mcp", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(|req: Request<hyper::body::Incoming>| async move {
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        let msg: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                        let Some(id) = msg.get("id").cloned().filter(|v| !v.is_null()) else {
                            return Ok::<_, std::convert::Infallible>(
                                Response::builder().status(StatusCode::ACCEPTED).body(Full::new(Bytes::new())).unwrap(),
                            );
                        };
                        let result = match msg["method"].as_str().unwrap_or("") {
                            "initialize" => json!({
                                "protocolVersion": MCP_PROTOCOL,
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "tiny-mcp", "version": "1"}
                            }),
                            "tools/list" => json!({"tools": [{
                                "name": "ping",
                                "description": "Health check",
                                "inputSchema": {"type": "object"},
                                "annotations": {"readOnlyHint": true}
                            }]}),
                            _ => json!({}),
                        };
                        Ok(Response::builder()
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())))
                            .unwrap())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(s), svc)
                        .await;
                });
            }
        });

        // Approve two skills: one default (per-workspace), one everywhere.
        let skills_root = host.ctx.cfg.home_dir.join(".agents/skills");
        for (name, everywhere) in [("local_skill", None), ("global_skill", Some(true))] {
            let sd = skills_root.join(name);
            std::fs::create_dir_all(&sd).unwrap();
            std::fs::write(sd.join("SKILL.md"), format!("---\nname: {name}\ndescription: test\n---\nBody\n")).unwrap();
            let id = format!("agents:{name}");
            let contents = crate::skills::read(&host.ctx, &id).unwrap();
            crate::skills::approve(&host.ctx, SkillApproveParams { skill_id: id, hash: contents.hash, everywhere }).unwrap();
        }
        // Leave one skill unapproved.
        let unapproved_dir = skills_root.join("unapproved_skill");
        std::fs::create_dir_all(&unapproved_dir).unwrap();
        std::fs::write(unapproved_dir.join("SKILL.md"), "---\nname: unapproved_skill\n---\nBody\n").unwrap();

        // Adding a connector must NOT auto-enable it in existing workspaces (ws_1 or ws_quick).
        let added = gw
            .call(m::CONNECTOR_ADD, json!({"url": url, "name": "Tiny"}))
            .await
            .unwrap();
        let cid = added["connector_id"].as_str().unwrap().to_string();
        assert_eq!(added["status"], "ok");
        for w in host.ctx.store.workspace_list().unwrap() {
            assert!(w.connectors.is_empty(), "connector auto-enabled on {}: {:?}", w.workspace_id, w.connectors);
            assert!(gw.list_tool_defs(&w.workspace_id).is_empty(), "tools leaked to {}", w.workspace_id);
        }

        // Adding a new workspace via workspace_add gets NO connectors and ALL approved skills.
        let extra = dir.path().join("extra_project");
        std::fs::create_dir_all(&extra).unwrap();
        let w_added = crate::api::workspace_add(
            &host,
            WorkspaceAddParams { path: extra.display().to_string(), name: None, kind: None, network: None },
        )
        .unwrap();
        assert!(w_added.connectors.is_empty());
        assert_eq!(w_added.skills, WorkspaceSkills { enabled: vec!["agents:local_skill".into()], project: true });
        assert!(gw.list_tool_defs(&w_added.workspace_id).is_empty());

        // Same for workspaces created via projects::create.
        let code = host.ctx.cfg.home_dir.join("Code");
        let w_proj = crate::projects::create(
            &host,
            ProjectCreateParams { path: None, parent: Some(code.display().to_string()), name: Some("from_phone".into()) },
        )
        .unwrap();
        assert!(w_proj.connectors.is_empty());
        assert_eq!(w_proj.skills, WorkspaceSkills { enabled: vec!["agents:local_skill".into()], project: true });
        assert!(gw.list_tool_defs(&w_proj.workspace_id).is_empty());

        // Explicitly enabling the connector on w_added exposes its tool only there.
        let updated = crate::api::workspace_update(
            &host,
            WorkspaceUpdateParams {
                workspace_id: w_added.workspace_id.clone(),
                connectors: Some(vec![cid.clone()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(updated.connectors, vec![cid]);
        let defs = gw.list_tool_defs(&w_added.workspace_id);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].1["name"], "tiny__ping");
        assert!(gw.list_tool_defs(&w_proj.workspace_id).is_empty());
        assert!(gw.list_tool_defs(QUICK_WORKSPACE_ID).is_empty());
    }
}
