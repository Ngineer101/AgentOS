//! Client API: JSON-RPC 2.0 over any line/frame transport.
//!
//! The same handler serves the local Unix socket (desktop, CLI) and the
//! encrypted relay tunnel (phone). Only the [`Principal`] differs: local
//! connections get every capability, paired devices get what they were
//! granted at pairing.

use crate::bus::BusMsg;
use crate::host::Host;
use crate::util::now_ms;
use agenthost_proto::jsonrpc::{codes, Message, Notification, Request, Response, RpcError};
use agenthost_proto::methods::{self as m, Capability};
use agenthost_proto::*;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

/// Who is on the other end of a connection.
#[derive(Debug, Clone)]
pub struct Principal {
    /// `None` for the local socket.
    pub device_id: Option<String>,
    pub capabilities: Vec<Capability>,
    /// For logs and the `device` field of prompts.
    pub label: String,
}

impl Principal {
    pub fn local() -> Self {
        Self {
            device_id: None,
            capabilities: Capability::desktop(),
            label: "local".into(),
        }
    }
}

/// Fail if another host answers on `path`. A second host must find this out
/// before it touches any socket: replacing the gateway's socket and then
/// exiting would leave the running host's MCP gateway unreachable.
pub async fn ensure_no_other_host(path: &Path) -> anyhow::Result<()> {
    if path.exists() && UnixStream::connect(path).await.is_ok() {
        anyhow::bail!("another host is already listening on {}", path.display());
    }
    Ok(())
}

/// Serve the Unix socket until the listener fails.
pub async fn serve_unix(host: Arc<Host>, path: &Path) -> anyhow::Result<JoinHandle<()>> {
    ensure_no_other_host(path).await?;
    if path.exists() {
        // A stale socket from a previous run.
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            // Owner-only: the socket mode already restricts this; double-check the peer.
            if let Ok(cred) = stream.peer_cred() {
                if cred.uid() != unsafe { libc::getuid() } {
                    host.ctx
                        .audit
                        .log("socket.refused", json!({"uid": cred.uid()}));
                    continue;
                }
            }
            let host = host.clone();
            tokio::spawn(async move { serve_stream(host, stream).await });
        }
    });
    Ok(task)
}

async fn serve_stream(host: Arc<Host>, stream: UnixStream) {
    let (r, mut w) = stream.into_split();
    let (in_tx, in_rx) = mpsc::channel::<String>(256);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(1024);
    let writer = tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            if w.write_all(line.as_bytes()).await.is_err() || w.write_all(b"\n").await.is_err() {
                break;
            }
        }
    });
    let reader = tokio::spawn(async move {
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if in_tx.send(line).await.is_err() {
                break;
            }
        }
    });
    serve_connection(host, Principal::local(), in_rx, out_tx).await;
    reader.abort();
    let _ = writer.await;
}

struct Conn {
    host: Arc<Host>,
    principal: Principal,
    out: mpsc::Sender<String>,
    subs: HashMap<String, JoinHandle<()>>,
    watchers: Vec<JoinHandle<()>>,
    /// Terminals this connection gets the output of, by terminal id.
    terminals: HashMap<String, crate::terminal::Attachment>,
    /// Browser tabs this connection gets the picture of, by tab id.
    browser_tabs: HashMap<String, crate::browser::Attachment>,
    greeted: bool,
    /// Set when the client paces streaming text (`delta_ack` in `hello`).
    delta_gate: Option<Arc<DeltaGate>>,
    pending_after: Option<After>,
    /// This connection in `Ctx::presence`.
    presence: u64,
    /// Last time `device_seen` was flushed to SQLite for this connection.
    last_seen_written: Option<std::time::Instant>,
}

/// Minimum interval between SQLite `devices.last_seen_at` updates per connection.
const DEVICE_SEEN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

impl Drop for Conn {
    fn drop(&mut self) {
        self.host.ctx.presence.gone(self.presence);
        for (_, t) in self.subs.drain() {
            t.abort();
        }
        for t in self.watchers.drain(..) {
            t.abort();
        }
    }
}

/// Serve one connection: messages in on `inbound`, out on `outbound`.
/// Returns when the client goes away or the device is revoked.
pub async fn serve_connection(
    host: Arc<Host>,
    principal: Principal,
    mut inbound: mpsc::Receiver<String>,
    outbound: mpsc::Sender<String>,
) {
    let mut bus = host.ctx.bus.subscribe();
    let presence = host.ctx.presence.connection();
    let mut conn = Conn {
        presence,
        host,
        principal,
        out: outbound,
        subs: HashMap::new(),
        watchers: vec![],
        terminals: HashMap::new(),
        browser_tabs: HashMap::new(),
        greeted: false,
        delta_gate: None,
        pending_after: None,
        last_seen_written: None,
    };
    loop {
        tokio::select! {
            line = inbound.recv() => {
                let Some(line) = line else { break };
                if line.trim().is_empty() { continue; }
                match Message::parse(&line) {
                    Ok(Message::Request(req)) => {
                        let id = req.id.clone();
                        let resp = match conn.handle(req).await {
                            Ok(v) => Response::ok(id, v),
                            Err(e) => Response::err(id, e),
                        };
                        if conn.out.send(Message::Response(resp).to_json()).await.is_err() { break; }
                        conn.after_response().await;
                    }
                    Ok(Message::Notification(n)) => conn.on_notification(n),
                    Ok(_) => {}
                    Err(e) => {
                        let _ = conn.out.send(Message::Response(Response::err(Value::Null, e)).to_json()).await;
                    }
                }
            }
            msg = bus.recv() => {
                match msg {
                    Ok(BusMsg::DeviceRevoked(id)) if conn.principal.device_id.as_deref() == Some(id.as_str()) => {
                        let n = Notification::new(m::N_DEVICE_REVOKED, json!({"device_id": id, "message": "This device was removed"}));
                        let _ = conn.out.send(Message::Notification(n).to_json()).await;
                        break;
                    }
                    Ok(BusMsg::PairingPending(p)) if conn.principal.capabilities.contains(&Capability::Admin) && conn.greeted => {
                        conn.notify(m::N_PAIRING_PENDING, serde_json::to_value(p).unwrap()).await;
                    }
                    Ok(BusMsg::PairingDone { pairing_id, result }) if conn.principal.capabilities.contains(&Capability::Admin) && conn.greeted => {
                        let mut v = result;
                        v["pairing_id"] = json!(pairing_id);
                        conn.notify(m::N_PAIRING_DONE, v).await;
                    }
                    Ok(BusMsg::ConnectorChanged(id)) if conn.principal.capabilities.contains(&Capability::Admin) && conn.greeted => {
                        conn.notify(m::N_CONNECTOR_CHANGED, json!({"connector_id": id})).await;
                    }
                    Ok(BusMsg::VoiceChanged(v)) if conn.greeted => {
                        conn.notify(m::N_VOICE_CHANGED, serde_json::to_value(v).unwrap()).await;
                    }
                    Ok(BusMsg::ScreenChanged(s)) if conn.greeted => {
                        conn.notify(m::N_SCREEN_CHANGED, serde_json::to_value(s).unwrap()).await;
                    }
                    Ok(BusMsg::AutomationChanged(a)) if conn.greeted => {
                        conn.notify(m::N_AUTOMATION_CHANGED, serde_json::to_value(a).unwrap()).await;
                    }
                    Ok(BusMsg::AgentLoginChanged(l)) if conn.greeted => {
                        conn.notify(m::N_AGENT_LOGIN_CHANGED, serde_json::to_value(l).unwrap()).await;
                    }
                    Ok(BusMsg::QuotaChanged(q)) if conn.principal.capabilities.contains(&Capability::Read) && conn.greeted => {
                        conn.notify(m::N_USAGE_QUOTA_CHANGED, serde_json::to_value(q).unwrap()).await;
                    }
                    Ok(BusMsg::NoteChanged(n)) if conn.greeted => {
                        conn.notify(m::N_NOTE_CHANGED, serde_json::to_value(n).unwrap()).await;
                    }
                    Ok(BusMsg::ReviewPinChanged(p)) if conn.greeted => {
                        conn.notify(m::N_REVIEW_PIN_CHANGED, serde_json::to_value(p).unwrap()).await;
                    }
                    Ok(BusMsg::MessagePinChanged(p)) if conn.greeted => {
                        conn.notify(m::N_MESSAGE_PIN_CHANGED, serde_json::to_value(p).unwrap()).await;
                    }
                    Ok(BusMsg::DecisionChanged(d)) if conn.greeted => {
                        conn.notify(m::N_DECISION_CHANGED, serde_json::to_value(d).unwrap()).await;
                    }
                    Ok(BusMsg::HostUpdateChanged(u)) if conn.greeted => {
                        conn.notify(m::N_HOST_UPDATE_CHANGED, serde_json::to_value(u).unwrap()).await;
                    }
                    Ok(BusMsg::MemoryChanged(c)) if conn.greeted => {
                        conn.notify(m::N_MEMORY_CHANGED, serde_json::to_value(c).unwrap()).await;
                    }
                    Ok(BusMsg::TerminalChanged(t)) if conn.principal.capabilities.contains(&Capability::Admin) && conn.greeted => {
                        if t.removed {
                            conn.terminals.remove(&t.terminal.terminal_id);
                        }
                        conn.notify(m::N_TERMINAL_CHANGED, serde_json::to_value(t).unwrap()).await;
                    }
                    Ok(BusMsg::BrowserChanged(b)) if conn.principal.capabilities.contains(&Capability::Admin) && conn.greeted => {
                        // A tab that closed sends no more pictures.
                        conn.browser_tabs.retain(|id, a| a.workspace_id != b.browser.workspace_id || b.browser.tabs.iter().any(|t| t.tab_id == *id));
                        conn.notify(m::N_BROWSER_CHANGED, serde_json::to_value(b).unwrap()).await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        }
    }
}

fn params<T: DeserializeOwned>(v: Value) -> Result<T, RpcError> {
    let v = if v.is_null() { json!({}) } else { v };
    serde_json::from_value(v).map_err(|e| RpcError::invalid_params(e.to_string()))
}

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError::internal(e.to_string())
}

fn to_value<T: serde::Serialize>(v: T) -> Result<Value, RpcError> {
    serde_json::to_value(v).map_err(internal)
}

/// Work to do right after a response is sent (replay after `events.subscribe`).
enum After {
    Replay {
        session_id: String,
        after_seq: i64,
        sub_id: String,
    },
    /// Start sending an attached terminal's output, from `offset`.
    Terminal { terminal_id: String, offset: u64 },
    /// Start sending an attached browser tab's pictures.
    Browser { tab_id: String },
}


impl Conn {
    /// A notification from the client. Only `session.delta_ack` exists, and
    /// it only releases streaming text this connection is already subscribed
    /// to, so it needs what `events.subscribe` needs and nothing more.
    fn on_notification(&mut self, n: Notification) {
        if !self.greeted
            || n.method != m::N_SESSION_DELTA_ACK
            || !self.principal.capabilities.contains(&Capability::Sessions)
        {
            return;
        }
        if let (Some(gate), Some(sid)) = (&self.delta_gate, n.params["session_id"].as_str()) {
            gate.ack(sid);
        }
    }

    async fn notify(&self, method: &str, params: Value) {
        let _ = self
            .out
            .send(Message::Notification(Notification::new(method, params)).to_json())
            .await;
    }

    async fn handle(&mut self, req: Request) -> Result<Value, RpcError> {
        let method = req.method.as_str();
        if !self.greeted && method != m::HELLO {
            return Err(RpcError::new(
                codes::HELLO_REQUIRED,
                "the first message must be hello",
            ));
        }
        let Some(cap) = m::required_capability(method) else {
            return Err(RpcError::new(
                codes::METHOD_NOT_FOUND,
                format!("unknown method {method}"),
            ));
        };
        if !self.principal.capabilities.contains(&cap) {
            self.host.ctx.audit.log(
                "capability.denied",
                json!({"method": method, "device_id": self.principal.device_id, "label": self.principal.label}),
            );
            return Err(RpcError::new(
                codes::CAPABILITY_DENIED,
                format!("this device may not call {method}"),
            )
            .with_data(json!({"required": cap})));
        }
        if let Some(d) = &self.principal.device_id {
            let due = self
                .last_seen_written
                .is_none_or(|t| t.elapsed() >= DEVICE_SEEN_INTERVAL);
            if due {
                let _ = self.host.ctx.store.device_seen(d);
                self.last_seen_written = Some(std::time::Instant::now());
            }
        }
        let h = self.host.clone();
        let p = req.params;
        match method {
            m::HELLO => {
                let hp: HelloParams = params(p)?;
                if hp.protocol_version < MIN_PROTOCOL_VERSION {
                    return Err(RpcError::new(
                        codes::UPDATE_REQUIRED,
                        format!(
                            "update required: this host needs client protocol {MIN_PROTOCOL_VERSION} or newer, the client speaks {}",
                            hp.protocol_version
                        ),
                    )
                    .with_data(json!({"min_protocol_version": MIN_PROTOCOL_VERSION, "protocol_version": PROTOCOL_VERSION})));
                }
                self.greeted = true;
                self.delta_gate = hp.delta_ack.then(|| Arc::new(DeltaGate::default()));
                to_value(HelloResult {
                    host_id: h.ctx.host_id.clone(),
                    host_version: crate::BUILD_VERSION.into(),
                    protocol_version: PROTOCOL_VERSION,
                    capabilities: self.principal.capabilities.clone(),
                    device_id: self.principal.device_id.clone(),
                })
            }
            m::HOST_INFO | m::HOST_CHECK => to_value(h.info()),
            m::HOST_UPDATE_STATUS => to_value(h.updater.status(&h)),
            m::HOST_UPDATE_CHECK => {
                let st = h.updater.check_now(&h).await.map_err(internal)?;
                to_value(st)
            }
            m::HOST_UPDATE_APPLY => to_value(h.updater.apply(h.clone())?),

            m::PROJECT_BROWSE => to_value(crate::projects::browse(&h, params(p)?)?),
            m::PROJECT_CREATE => to_value(crate::projects::create(&h, params(p)?)?),
            m::PROJECT_SET_ROOTS => to_value(crate::projects::set_roots(&h, params(p)?)?),

            m::MODEL_GATEWAY_LIST => to_value(h.ctx.models.list()),
            m::MODEL_GATEWAY_SET => {
                let gw = h.ctx.models.set(params(p)?)?;
                h.ctx.audit.log("model_gateway.set", json!({"kind": gw.kind}));
                to_value(gw)
            }
            m::MODEL_GATEWAY_REMOVE => {
                let r: ModelGatewayRef = params(p)?;
                h.ctx.models.remove(r.kind)?;
                h.ctx.audit.log("model_gateway.removed", json!({"kind": r.kind}));
                Ok(json!({"removed": true}))
            }

            m::AGENT_PROFILE_LIST => to_value(h.ctx.store.profile_list().map_err(internal)?),
            m::AGENT_PROFILE_ADD => to_value(crate::profiles::add(&h, params(p)?)?),
            m::AGENT_PROFILE_REMOVE => {
                let id: IdParams = params(p)?;
                crate::profiles::remove(&h, &id.id)?;
                Ok(json!({"removed": true}))
            }

            m::AGENT_LOGIN_START => {
                let here = self.principal.device_id.is_none();
                to_value(h.logins.start(params(p)?, here, &self.principal.label).await?)
            }
            m::AGENT_LOGIN_CODE => to_value(h.logins.code(params(p)?)?),
            m::AGENT_LOGIN_CANCEL => {
                let r: AgentLoginRef = params(p)?;
                h.logins.cancel(&r.login_id);
                Ok(json!({"cancelled": true}))
            }

            m::SKILL_LIST => {
                let lp: SkillListParams = params(p)?;
                to_value(crate::skills::list_for(&h.ctx, lp.workspace_id.as_deref())?)
            }
            m::SKILL_READ => {
                let rp: SkillReadParams = params(p)?;
                to_value(crate::skills::read(&h.ctx, &rp.skill_id)?)
            }
            m::SKILL_APPROVE => to_value(crate::skills::approve(&h.ctx, params(p)?)?),
            m::SKILL_UPDATE => to_value(crate::skills::update(&h.ctx, params(p)?)?),
            m::SKILL_REVOKE => {
                let id: IdParams = params(p)?;
                crate::skills::revoke(&h.ctx, &id.id)?;
                Ok(json!({"revoked": true}))
            }

            m::WORKSPACE_LIST => to_value(h.ctx.store.workspace_list().map_err(internal)?),
            m::WORKSPACE_ADD => to_value(workspace_add(&h, params(p)?)?),
            m::WORKSPACE_UPDATE => to_value(workspace_update(&h, params(p)?)?),
            m::WORKSPACE_REMOVE => {
                let id: IdParams = params(p)?;
                if id.id == QUICK_WORKSPACE_ID {
                    return Err(RpcError::invalid_params(
                        "Quick tasks is built in; turn its open web or connectors off instead",
                    ));
                }
                let live = h
                    .ctx
                    .store
                    .session_list(Some(&id.id))
                    .map_err(internal)?
                    .into_iter()
                    .filter(|s| !s.state.is_terminal())
                    .count();
                if live > 0 {
                    return Err(RpcError::invalid_state(format!(
                        "end the {live} live session(s) in this workspace first"
                    )));
                }
                if !h.ctx.store.workspace_remove(&id.id).map_err(internal)? {
                    return Err(RpcError::not_found("no such workspace"));
                }
                Ok(json!({"removed": true}))
            }

            m::SESSION_LIST => {
                let lp: SessionListParams = params(p)?;
                let list: Vec<Session> = h
                    .ctx
                    .store
                    .session_list(lp.workspace_id.as_deref())
                    .map_err(internal)?
                    .into_iter()
                    .filter(|s| s.archived_at.is_some() == lp.archived)
                    .collect();
                if lp.watch {
                    self.watch_sessions(lp.workspace_id.clone());
                }
                to_value(list)
            }
            m::SESSION_GET => {
                let r: SessionRef = params(p)?;
                let s = h
                    .ctx
                    .store
                    .session_get(&r.session_id)
                    .map_err(internal)?
                    .ok_or_else(|| RpcError::not_found("no such session"))?;
                to_value(s)
            }
            m::SESSION_CREATE => {
                let cp: SessionCreateParams = params(p)?;
                to_value(h.sessions.create(cp, Some(&self.principal.label)).await?)
            }
            m::SESSION_SET_CONFIG => {
                let sp: SessionSetConfigParams = params(p)?;
                to_value(h.sessions.set_config(sp).await?)
            }
            m::SESSION_SIDE_ASK => {
                let sp: SessionSideAskParams = params(p)?;
                to_value(h.sessions.side_ask(sp).await?)
            }
            m::SESSION_FORK_PREVIEW => {
                let fp: SessionForkPreviewParams = params(p)?;
                to_value(h.sessions.fork_preview(fp).await?)
            }
            m::SESSION_FORK => {
                let fp: SessionForkParams = params(p)?;
                to_value(h.sessions.fork(fp, Some(&self.principal.label)).await?)
            }
            m::SESSION_PROMPT => {
                let pp: SessionPromptParams = params(p)?;
                to_value(h.sessions.prompt(pp, &self.principal.label)?)
            }
            m::SESSION_CANCEL => {
                let r: SessionRef = params(p)?;
                h.sessions.cancel(&r.session_id)?;
                Ok(json!({"ok": true}))
            }
            m::SESSION_PROMPT_REMOVE => {
                let r: SessionPromptRemoveParams = params(p)?;
                h.sessions.remove_prompt(r).await?;
                Ok(json!({"ok": true}))
            }
            m::SESSION_EDIT_PREVIEW => {
                let ep: SessionEditPreviewParams = params(p)?;
                to_value(h.sessions.edit_preview(ep).await?)
            }
            m::SESSION_EDIT_PROMPT => {
                let ep: SessionEditPromptParams = params(p)?;
                to_value(h.sessions.edit_prompt(ep, &self.principal.label).await?)
            }
            m::SESSION_QUEUE_RESUME => {
                let r: SessionRef = params(p)?;
                h.sessions.resume_queue(&r.session_id)?;
                Ok(json!({"ok": true}))
            }
            m::SESSION_END => {
                let r: SessionRef = params(p)?;
                h.sessions.end(&r.session_id).await?;
                Ok(json!({"ok": true}))
            }
            m::SESSION_ARCHIVE => {
                let r: SessionRef = params(p)?;
                to_value(h.sessions.set_archived(&r.session_id, true).await?)
            }
            m::SESSION_RENAME => {
                let r: agenthost_proto::SessionRenameParams = params(p)?;
                to_value(h.sessions.rename(&r.session_id, r.title.as_deref())?)
            }
            m::SESSION_CHANGES => {
                let r: SessionRef = params(p)?;
                to_value(crate::files::changes(&h.ctx, &r.session_id).await?)
            }
            m::SESSION_FILES => {
                let r: SessionRef = params(p)?;
                to_value(crate::files::list(&h.ctx, &r.session_id).await?)
            }
            m::SESSION_FILE_READ => to_value(crate::files::read(&h.ctx, params(p)?).await?),
            m::SESSION_FILE_READ_BYTES => to_value(crate::files::read_bytes(&h.ctx, params(p)?).await?),
            m::SESSION_FILE_SEARCH => to_value(crate::files::search(&h.ctx, params(p)?).await?),
            m::SESSION_PIN => {
                let r: agenthost_proto::SessionPinParams = params(p)?;
                to_value(h.sessions.set_pinned(&r.session_id, r.pinned)?)
            }
            m::SESSION_UNARCHIVE => {
                let r: SessionRef = params(p)?;
                to_value(h.sessions.set_archived(&r.session_id, false).await?)
            }
            m::SESSION_RESUME => {
                let r: SessionRef = params(p)?;
                to_value(h.sessions.resume(&r.session_id).await?)
            }
            m::SESSION_HANDOFF => {
                let hp: SessionHandoffParams = params(p)?;
                to_value(h.sessions.handoff(hp, &self.principal.label).await?)
            }
            m::WORKSPACE_SET_DEFAULT_AGENT => {
                let dp: WorkspaceDefaultAgentParams = params(p)?;
                to_value(workspace_set_default_agent(&h, dp)?)
            }

            m::EVENTS_SUBSCRIBE => {
                let sp: EventsSubscribeParams = params(p)?;
                h.ctx
                    .store
                    .session_get(&sp.session_id)
                    .map_err(internal)?
                    .ok_or_else(|| RpcError::not_found("no such session"))?;
                let sub_id = crate::util::new_id("sub");
                // Count what will be replayed; the replay itself starts after the response.
                let pending = h
                    .ctx
                    .store
                    .events_count_after(&sp.session_id, sp.after_seq)
                    .map_err(internal)?;
                self.pending_after = Some(After::Replay {
                    session_id: sp.session_id,
                    after_seq: sp.after_seq,
                    sub_id: sub_id.clone(),
                });
                to_value(EventsSubscribeResult {
                    subscription_id: sub_id,
                    replayed: pending,
                })
            }
            m::EVENTS_UNSUBSCRIBE => {
                #[derive(serde::Deserialize)]
                struct U {
                    subscription_id: String,
                }
                let u: U = params(p)?;
                if let Some(t) = self.subs.remove(&u.subscription_id) {
                    t.abort();
                }
                Ok(json!({"ok": true}))
            }

            m::APPROVAL_LIST => to_value(h.gateway_pending()),
            m::BUILTIN_LIST | m::BUILTIN_SET_POLICY | m::APPROVAL_SETTINGS | m::APPROVAL_SET_STILL_ASK => {
                h.connector_call(method, p).await
            }
            m::SESSION_SET_APPROVAL_MODE => {
                let r: agenthost_proto::SessionApprovalModeParams = params(p)?;
                to_value(h.sessions.set_approval_mode(&r)?)
            }
            m::SESSION_ALLOW_HOST => {
                let r: agenthost_proto::SessionAllowHostParams = params(p)?;
                let host = session_host(&r.host)?;
                let port = r.port.unwrap_or(443);
                if port == 0 {
                    return Err(RpcError::invalid_params("port must be 1 to 65535"));
                }
                if h.ctx.store.session_get(&r.session_id).map_err(|e| RpcError::internal(e.to_string()))?.is_none() {
                    return Err(RpcError::not_found(format!("no session {}", r.session_id)));
                }
                crate::session::allow_host(&h.ctx, &r.session_id, &host, port)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                let s = h.ctx.store.session_get(&r.session_id).map_err(|e| RpcError::internal(e.to_string()))?;
                to_value(s)
            }
            m::APPROVAL_RESPOND => {
                let ap: ApprovalRespondParams = params(p)?;
                h.approval_respond(&ap, &self.principal)?;
                Ok(json!({"ok": true}))
            }
            m::DECISION_LIST => {
                let dp: DecisionListParams = params(p)?;
                to_value(h.gateway_decisions(dp.session_id.as_deref()))
            }
            m::DECISION_ANSWER => {
                let dp: DecisionAnswerParams = params(p)?;
                h.decision_answer(&dp, &self.principal)?;
                Ok(json!({"ok": true}))
            }
            m::REVIEW_PIN_LIST => {
                let r: SessionRef = params(p)?;
                if h.ctx.store.session_get(&r.session_id).map_err(internal)?.is_none() {
                    return Err(RpcError::not_found(format!("no session {}", r.session_id)));
                }
                to_value(h.ctx.store.review_pin_list(&r.session_id).map_err(internal)?)
            }
            m::REVIEW_PIN_ADD => {
                let ap: ReviewPinAddParams = params(p)?;
                if h.ctx.store.session_get(&ap.session_id).map_err(internal)?.is_none() {
                    return Err(RpcError::not_found(format!("no session {}", ap.session_id)));
                }
                let path = validate_review_pin_path(&ap.path).map_err(RpcError::invalid_params)?;
                let note = ap.note.trim();
                if note.is_empty() {
                    return Err(RpcError::invalid_params("pin note must not be empty"));
                }
                if note.len() > MAX_REVIEW_PIN_NOTE {
                    return Err(RpcError::invalid_params(format!(
                        "pin note exceeds {MAX_REVIEW_PIN_NOTE} bytes"
                    )));
                }
                if h.ctx.store.review_pin_count(&ap.session_id).map_err(internal)? >= MAX_REVIEW_PINS_PER_SESSION {
                    return Err(RpcError::invalid_params(format!(
                        "a session can have at most {MAX_REVIEW_PINS_PER_SESSION} review pins"
                    )));
                }
                let snippet = ap
                    .snippet
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| crate::util::truncate(s, MAX_REVIEW_PIN_SNIPPET).0);
                let end_line = if ap.end_line < ap.start_line { ap.start_line } else { ap.end_line };
                let now = crate::util::now_ms();
                let pin = ReviewPin {
                    pin_id: crate::util::new_id("pin"),
                    session_id: ap.session_id.clone(),
                    path,
                    start_line: ap.start_line,
                    end_line,
                    snippet,
                    note: note.to_string(),
                    status: ReviewPinStatus::Queued,
                    applied_seq: None,
                    created_at: now,
                    updated_at: now,
                };
                h.ctx.store.review_pin_insert(&pin).map_err(internal)?;
                h.ctx.bus.publish(BusMsg::ReviewPinChanged(ReviewPinChanged {
                    session_id: pin.session_id.clone(),
                    pin_id: pin.pin_id.clone(),
                    pin: Some(pin.clone()),
                    removed: false,
                }));
                to_value(pin)
            }
            m::REVIEW_PIN_UPDATE => {
                let up: ReviewPinUpdateParams = params(p)?;
                let note = up.note.trim();
                if note.is_empty() {
                    return Err(RpcError::invalid_params("pin note must not be empty"));
                }
                if note.len() > MAX_REVIEW_PIN_NOTE {
                    return Err(RpcError::invalid_params(format!(
                        "pin note exceeds {MAX_REVIEW_PIN_NOTE} bytes"
                    )));
                }
                let updated = h
                    .ctx
                    .store
                    .review_pin_update(&up.pin_id, note, up.start_line, up.end_line)
                    .map_err(|e| RpcError::invalid_params(e.to_string()))?
                    .ok_or_else(|| RpcError::not_found(format!("no review pin {}", up.pin_id)))?;
                h.ctx.bus.publish(BusMsg::ReviewPinChanged(ReviewPinChanged {
                    session_id: updated.session_id.clone(),
                    pin_id: updated.pin_id.clone(),
                    pin: Some(updated.clone()),
                    removed: false,
                }));
                to_value(updated)
            }
            m::REVIEW_PIN_REMOVE => {
                let r: ReviewPinRef = params(p)?;
                let removed = h.ctx.store.review_pin_remove(&r.pin_id).map_err(internal)?;
                if let Some(pin) = removed {
                    h.ctx.bus.publish(BusMsg::ReviewPinChanged(ReviewPinChanged {
                        session_id: pin.session_id,
                        pin_id: pin.pin_id,
                        pin: None,
                        removed: true,
                    }));
                    Ok(json!({"removed": true}))
                } else {
                    Ok(json!({"removed": false}))
                }
            }
            m::REVIEW_PIN_APPLY => {
                let ap: ReviewPinApplyParams = params(p)?;
                if h.ctx.store.session_get(&ap.session_id).map_err(internal)?.is_none() {
                    return Err(RpcError::not_found(format!("no session {}", ap.session_id)));
                }
                let all_pins = h.ctx.store.review_pin_list(&ap.session_id).map_err(internal)?;
                let queued: Vec<ReviewPin> = match ap.pin_ids.as_ref() {
                    Some(ids) => all_pins
                        .into_iter()
                        .filter(|pin| pin.status == ReviewPinStatus::Queued && ids.contains(&pin.pin_id))
                        .collect(),
                    None => all_pins
                        .into_iter()
                        .filter(|pin| pin.status == ReviewPinStatus::Queued)
                        .collect(),
                };
                if queued.is_empty() {
                    return Err(RpcError::invalid_params("no queued review pins to apply"));
                }
                let mut prompt_text = String::from("Apply these spatial review pins in one pass:\n");
                for (i, pin) in queued.iter().enumerate() {
                    let loc = match (pin.start_line, pin.end_line) {
                        (0, _) => "file".to_string(),
                        (s, e) if e <= s => format!("line {s}"),
                        (s, e) => format!("lines {s}-{e}"),
                    };
                    prompt_text.push_str(&format!("\n{}. `{}` ({loc}) [{}]\n", i + 1, pin.path, pin.pin_id));
                    if let Some(snip) = &pin.snippet {
                        for line in snip.lines().take(6) {
                            prompt_text.push_str(&format!("> {line}\n"));
                        }
                    }
                    prompt_text.push_str(&format!("Directive: {}\n", pin.note));
                }
                if let Some(extra) = ap.extra_note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    prompt_text.push_str(&format!("\nAdditional instruction: {extra}\n"));
                }
                let prompt = h.sessions.prompt(
                    SessionPromptParams {
                        session_id: ap.session_id.clone(),
                        text: prompt_text,
                        prompt_id: crate::util::new_id("pinp"),
                        attachments: vec![],
                    },
                    &self.principal.label,
                )?;
                let pin_ids: Vec<String> = queued.iter().map(|pin| pin.pin_id.clone()).collect();
                let updated = h
                    .ctx
                    .store
                    .review_pin_mark_applying(&ap.session_id, &pin_ids, prompt.seq)
                    .map_err(internal)?;
                let _ = h.ctx.append(
                    &ap.session_id,
                    EventType::PinBatchApplied,
                    json!({
                        "pin_ids": pin_ids,
                        "count": updated.len(),
                        "prompt_seq": prompt.seq,
                        "device": self.principal.label,
                    }),
                );
                for pin in updated {
                    h.ctx.bus.publish(BusMsg::ReviewPinChanged(ReviewPinChanged {
                        session_id: pin.session_id.clone(),
                        pin_id: pin.pin_id.clone(),
                        pin: Some(pin),
                        removed: false,
                    }));
                }
                to_value(ReviewPinApplyResult { prompt, pin_ids })
            }
            m::MESSAGE_PIN_LIST => {
                let r: SessionRef = params(p)?;
                if h.ctx.store.session_get(&r.session_id).map_err(internal)?.is_none() {
                    return Err(RpcError::not_found(format!("no session {}", r.session_id)));
                }
                to_value(h.ctx.store.message_pin_list(&r.session_id).map_err(internal)?)
            }
            m::MESSAGE_PIN_ADD => {
                let ap: MessagePinAddParams = params(p)?;
                if h.ctx.store.session_get(&ap.session_id).map_err(internal)?.is_none() {
                    return Err(RpcError::not_found(format!("no session {}", ap.session_id)));
                }
                let block_anchor = match ap.block_anchor.as_deref() {
                    Some(raw) if !raw.trim().is_empty() => {
                        Some(validate_block_anchor(raw).map_err(RpcError::invalid_params)?)
                    }
                    _ => None,
                };
                let ev = h
                    .ctx
                    .store
                    .event_get(&ap.session_id, ap.event_seq)
                    .map_err(internal)?
                    .ok_or_else(|| RpcError::not_found(format!("no event {}", ap.event_seq)))?;
                let existing = h
                    .ctx
                    .store
                    .message_pin_find(&ap.session_id, ap.event_seq, block_anchor.as_deref())
                    .map_err(internal)?;
                if existing.is_none()
                    && h.ctx.store.message_pin_count(&ap.session_id).map_err(internal)?
                        >= MAX_MESSAGE_PINS_PER_SESSION
                {
                    return Err(RpcError::invalid_params(format!(
                        "a session can have at most {MAX_MESSAGE_PINS_PER_SESSION} pinned messages"
                    )));
                }
                let raw_excerpt = ap
                    .excerpt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| default_pin_excerpt(&ev));
                let excerpt = crate::util::truncate(&raw_excerpt, MAX_MESSAGE_PIN_EXCERPT).0;
                let raw_title = ap
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| derive_pin_title(&excerpt, ev.kind));
                let title = crate::util::truncate(&raw_title, MAX_MESSAGE_PIN_TITLE).0;
                let kind = if block_anchor.is_some() {
                    MessagePinKind::Section
                } else {
                    match ev.kind {
                        EventType::Prompt => MessagePinKind::Prompt,
                        EventType::DecisionRequested | EventType::DecisionResolved => {
                            MessagePinKind::Decision
                        }
                        _ => ap.kind,
                    }
                };
                let now = crate::util::now_ms();
                let pin = MessagePin {
                    pin_id: crate::util::new_id("mpin"),
                    session_id: ap.session_id.clone(),
                    event_seq: ap.event_seq,
                    block_anchor,
                    kind,
                    title,
                    excerpt,
                    created_at: now,
                    updated_at: now,
                };
                let saved = h.ctx.store.message_pin_upsert(&pin).map_err(internal)?;
                h.ctx.bus.publish(BusMsg::MessagePinChanged(MessagePinChanged {
                    session_id: saved.session_id.clone(),
                    pin_id: saved.pin_id.clone(),
                    pin: Some(saved.clone()),
                    removed: false,
                }));
                to_value(saved)
            }
            m::MESSAGE_PIN_UPDATE => {
                let up: MessagePinUpdateParams = params(p)?;
                let title = up.title.trim();
                if title.is_empty() {
                    return Err(RpcError::invalid_params("pin title must not be empty"));
                }
                let title = crate::util::truncate(title, MAX_MESSAGE_PIN_TITLE).0;
                let updated = h
                    .ctx
                    .store
                    .message_pin_update(&up.pin_id, &title)
                    .map_err(internal)?
                    .ok_or_else(|| RpcError::not_found(format!("no message pin {}", up.pin_id)))?;
                h.ctx.bus.publish(BusMsg::MessagePinChanged(MessagePinChanged {
                    session_id: updated.session_id.clone(),
                    pin_id: updated.pin_id.clone(),
                    pin: Some(updated.clone()),
                    removed: false,
                }));
                to_value(updated)
            }
            m::MESSAGE_PIN_REMOVE => {
                let r: MessagePinRef = params(p)?;
                let removed = h.ctx.store.message_pin_remove(&r.pin_id).map_err(internal)?;
                if let Some(pin) = removed {
                    h.ctx.bus.publish(BusMsg::MessagePinChanged(MessagePinChanged {
                        session_id: pin.session_id,
                        pin_id: pin.pin_id,
                        pin: None,
                        removed: true,
                    }));
                    Ok(json!({"removed": true}))
                } else {
                    Ok(json!({"removed": false}))
                }
            }

            m::CONNECTOR_LIST
            | m::CONNECTOR_ADD
            | m::CONNECTOR_UPDATE
            | m::CONNECTOR_REMOVE
            | m::CONNECTOR_SIGN_IN
            | m::CONNECTOR_REFRESH
            | m::CONNECTOR_SEARCH => h.connector_call(method, p).await,

            m::UPLOAD_BEGIN => to_value(h.ctx.uploads.begin(params(p)?)?),
            m::UPLOAD_APPEND => to_value(h.ctx.uploads.append(params(p)?)?),
            m::UPLOAD_FINISH => {
                let r: UploadRef = params(p)?;
                to_value(h.ctx.uploads.finish(&r.upload_id)?)
            }

            m::ATTACHMENT_READ => to_value(h.ctx.uploads.read(&params(p)?)?),

            m::VOICE_STATUS => to_value(h.ctx.voice.status()),

            m::SCREEN_STATUS => to_value(h.screen.status()),
            m::SCREEN_SET_POLICY => to_value(h.screen.set_policy(params(p)?).await?),
            m::SCREEN_START => {
                let sp: ScreenStartParams = params(p)?;
                let who = device_display_name(&self.principal.label).to_string();
                to_value(h.screen.start(sp, self.principal.device_id.clone(), &who).await?)
            }
            m::SCREEN_STOP => {
                h.screen.stop(&format!("stopped by {}", device_display_name(&self.principal.label))).await;
                to_value(h.screen.status())
            }
            // Only valid as the first message of a tunnel, which the relay
            // connector handles before this connection exists.
            m::SCREEN_ATTACH => Err(RpcError::invalid_params(
                "screen.attach must be the first message on a new device tunnel",
            )),
            m::CLIENT_PRESENCE => {
                let pp: ClientPresenceParams = params(p)?;
                h.ctx.presence.set(self.presence, pp.active);
                Ok(json!({}))
            }
            m::PUSH_STATUS => to_value(h.push.status(self.principal.device_id.as_deref())?),
            m::PUSH_SET_KEY => {
                h.push.set_key(params(p)?, device_display_name(&self.principal.label))?;
                to_value(h.push.status(self.principal.device_id.as_deref())?)
            }
            m::PUSH_CLEAR_KEY => {
                h.push.clear_key()?;
                to_value(h.push.status(self.principal.device_id.as_deref())?)
            }
            m::PUSH_REGISTER | m::PUSH_UNREGISTER | m::PUSH_SET_PREFS => {
                let Some(d) = self.principal.device_id.clone() else {
                    return Err(RpcError::invalid_params(
                        "only a paired phone registers for notifications",
                    ));
                };
                match method {
                    m::PUSH_REGISTER => h.push.register(&d, params(p)?)?,
                    m::PUSH_UNREGISTER => h.push.unregister(&d)?,
                    _ => {
                        let sp: PushSetPrefsParams = params(p)?;
                        h.push.set_prefs(&d, &sp.prefs)?
                    }
                }
                to_value(h.push.status(Some(&d))?)
            }
            m::PUSH_TEST => {
                let tp: PushTestParams = params(p)?;
                // A phone tests only itself.
                let target = self.principal.device_id.clone().or(tp.device_id);
                to_value(h.push.test(target.as_deref()).await?)
            }
            m::VOICE_DOWNLOAD => to_value(h.ctx.voice.download()),
            m::VOICE_TRANSCRIBE => {
                let vp: VoiceTranscribeParams = params(p)?;
                let (_, path) = h.ctx.uploads.get(&vp.attachment_id)?;
                let r = h.ctx.voice.transcribe(&path, vp.language).await;
                h.ctx.uploads.remove(&vp.attachment_id);
                to_value(VoiceTranscribeResult { text: r? })
            }
            m::VOICE_STREAM_BEGIN => {
                let stream_id = h.ctx.voice.stream_begin(params(p)?).await?;
                to_value(VoiceStreamBeginResult { stream_id })
            }
            m::VOICE_STREAM_APPEND => to_value(VoiceStreamText { text: h.ctx.voice.stream_append(params(p)?).await? }),
            m::VOICE_STREAM_FINISH => to_value(VoiceStreamText { text: h.ctx.voice.stream_finish(params(p)?).await? }),

            m::AUTOMATION_LIST => to_value(h.automations.list()?),
            m::AUTOMATION_GET => {
                let r: AutomationRef = params(p)?;
                to_value(h.automations.get(&r.automation_id)?)
            }
            m::AUTOMATION_CREATE => {
                let admin = self.principal.capabilities.contains(&Capability::Admin);
                to_value(h.automations.create(params(p)?, admin)?)
            }
            m::AUTOMATION_UPDATE => {
                let admin = self.principal.capabilities.contains(&Capability::Admin);
                to_value(h.automations.update(params(p)?, admin)?)
            }
            m::AUTOMATION_DELETE => {
                let r: AutomationRef = params(p)?;
                let admin = self.principal.capabilities.contains(&Capability::Admin);
                h.automations.delete(&r.automation_id, admin)?;
                Ok(json!({"removed": true}))
            }
            m::AUTOMATION_RUN_NOW => {
                let r: AutomationRef = params(p)?;
                let admin = self.principal.capabilities.contains(&Capability::Admin);
                to_value(h.automations.run_now(&r.automation_id, admin).await?)
            }
            m::AUTOMATION_RUNS => to_value(h.automations.runs(&params(p)?)?),
            m::AUTOMATION_CHECK_SCHEDULE => {
                let sp: ScheduleCheckParams = params(p)?;
                to_value(h.automations.check_schedule(&sp.cron))
            }

            m::NOTE_LIST => to_value(crate::notes::list(&h.ctx, &params(p)?)?),
            m::NOTE_CREATE => to_value(crate::notes::create(&h.ctx, params(p)?)?),
            m::NOTE_UPDATE => to_value(crate::notes::update(&h.ctx, params(p)?)?),
            m::NOTE_DELETE => {
                let r: NoteRef = params(p)?;
                crate::notes::delete(&h.ctx, &r.note_id)?;
                Ok(json!({"removed": true}))
            }

            m::STATS_GET => to_value(crate::stats::get(&h.ctx, &params(p)?)?),
            m::USAGE_GET => {
                let builtins = h
                    .connectors
                    .get()
                    .map(|c| c.builtin_tool_defs())
                    .unwrap_or_else(|| {
                        crate::mcp::default_builtin_tool_defs(h.browsers.support().available, true)
                    });
                to_value(crate::usage::get(&h.ctx, &builtins, &params(p)?)?)
            }
            m::USAGE_SESSION => {
                let builtins = h
                    .connectors
                    .get()
                    .map(|c| c.builtin_tool_defs())
                    .unwrap_or_else(|| {
                        crate::mcp::default_builtin_tool_defs(h.browsers.support().available, true)
                    });
                to_value(crate::usage::session_detail(&h.ctx, &builtins, &params(p)?)?)
            }
            m::USAGE_SET_DEFERRAL => to_value(crate::usage::set_deferral(&h.ctx, params(p)?)?),
            m::USAGE_QUOTAS => {
                let qp: UsageQuotasParams = params(p)?;
                to_value(crate::usage::quotas::get(&h.ctx, &qp).await?)
            }

            m::MEMORY_PAGES => to_value(crate::memories::pages(&h.ctx, &params(p)?)?),
            m::MEMORY_PAGE_SAVE => to_value(crate::memories::page_save(&h.ctx, params(p)?)?),
            m::MEMORY_PAGE_DELETE => to_value(crate::memories::page_delete(&h.ctx, &params(p)?)?),
            m::MEMORY_REVISIONS => to_value(crate::memories::revisions(&h.ctx, &params(p)?)?),
            m::MEMORY_REVERT => to_value(crate::memories::revert(&h.ctx, &params(p)?)?),
            m::MEMORY_CONSOLIDATE => to_value(crate::memories::consolidate(&h.ctx, &params(p)?)?),

            m::TERMINAL_LIST => to_value(TerminalList { terminals: h.terminals.list() }),
            m::TERMINAL_OPEN => to_value(h.terminals.open(params(p)?)?),
            m::TERMINAL_ATTACH => {
                let ap: TerminalAttachParams = params(p)?;
                let term = h.terminals.get(&ap.terminal_id)?;
                // Attaching again starts over: the old attachment goes first.
                self.terminals.remove(&ap.terminal_id);
                let (reader, offset, end) = term.attach();
                let terminal = term.describe();
                self.terminals.insert(ap.terminal_id.clone(), crate::terminal::Attachment::new(term, reader));
                // Output follows the response, never overtakes it.
                self.pending_after = Some(After::Terminal { terminal_id: ap.terminal_id, offset });
                to_value(TerminalAttachResult { terminal, offset, end })
            }
            m::TERMINAL_DETACH => {
                let r: TerminalRef = params(p)?;
                self.terminals.remove(&r.terminal_id);
                Ok(json!({"ok": true}))
            }
            m::TERMINAL_INPUT => {
                h.terminals.input(params(p)?)?;
                Ok(json!({"ok": true}))
            }
            m::TERMINAL_RESIZE => to_value(h.terminals.resize(params(p)?)?),
            m::TERMINAL_ACK => {
                let ap: TerminalAckParams = params(p)?;
                let a = self.terminals.get(&ap.terminal_id).ok_or_else(|| RpcError::invalid_state("not attached to this terminal"))?;
                a.ack(ap.offset);
                Ok(json!({"ok": true}))
            }
            m::TERMINAL_CLOSE => {
                let r: TerminalRef = params(p)?;
                self.terminals.remove(&r.terminal_id);
                h.terminals.close(&r.terminal_id)?;
                Ok(json!({"removed": true}))
            }

            m::BROWSER_LIST => to_value(h.browsers.list()),
            m::BROWSER_OPEN => to_value(h.browsers.open(params(p)?).await?),
            m::BROWSER_NAVIGATE => to_value(h.browsers.navigate(params(p)?).await?),
            m::BROWSER_RESIZE => to_value(h.browsers.resize(params(p)?).await?),
            m::BROWSER_ATTACH => {
                let ap: BrowserAttachParams = params(p)?;
                // Attaching again starts over: the old attachment goes first.
                self.browser_tabs.remove(&ap.tab_id);
                let a = h.browsers.attach(&ap.tab_id).await?;
                self.browser_tabs.insert(ap.tab_id.clone(), a);
                // Pictures follow the response, never overtake it.
                self.pending_after = Some(After::Browser { tab_id: ap.tab_id });
                Ok(json!({"ok": true}))
            }
            m::BROWSER_DETACH => {
                let r: BrowserTabRef = params(p)?;
                self.browser_tabs.remove(&r.tab_id);
                Ok(json!({"ok": true}))
            }
            m::BROWSER_ACK => {
                let ap: BrowserAckParams = params(p)?;
                let a = self.browser_tabs.get(&ap.tab_id).ok_or_else(|| RpcError::invalid_state("not attached to this tab"))?;
                a.ack(ap.frame_id);
                Ok(json!({"ok": true}))
            }
            m::BROWSER_INPUT => {
                h.browsers.input(params(p)?).await?;
                Ok(json!({"ok": true}))
            }
            m::BROWSER_SELECTION => {
                let r: BrowserTabRef = params(p)?;
                to_value(h.browsers.selection(&r.tab_id).await?)
            }
            m::BROWSER_CLOSE_TAB => {
                let r: BrowserTabRef = params(p)?;
                self.browser_tabs.remove(&r.tab_id);
                h.browsers.close_tab(&r.tab_id).await?;
                Ok(json!({"removed": true}))
            }
            m::BROWSER_STOP => {
                let r: BrowserWorkspaceRef = params(p)?;
                h.browsers.stop(&r.workspace_id).await;
                Ok(json!({"ok": true}))
            }
            m::BROWSER_CLEAR => {
                let r: BrowserWorkspaceRef = params(p)?;
                h.browsers.clear(&r.workspace_id).await?;
                Ok(json!({"ok": true}))
            }
            m::BROWSER_WINDOW => {
                let wp: BrowserWindowParams = params(p)?;
                // Its tabs go with the browser that showed them.
                self.browser_tabs.retain(|_, a| a.workspace_id != wp.workspace_id);
                to_value(h.browsers.open_window(wp).await?)
            }

            m::DEVICE_LIST
            | m::DEVICE_PAIR_START
            | m::DEVICE_PAIR_CONFIRM
            | m::DEVICE_RENAME
            | m::DEVICE_REVOKE
            | m::RELAY_SET => h.device_call(method, p).await,

            _ => Err(RpcError::new(
                codes::METHOD_NOT_FOUND,
                format!("unknown method {method}"),
            )),
        }
    }

    async fn after_response(&mut self) {
        match self.pending_after.take() {
            Some(After::Replay { session_id, after_seq, sub_id }) => {
                let t = spawn_subscription(self.host.clone(), self.out.clone(), session_id, after_seq, self.delta_gate.clone());
                self.subs.insert(sub_id, t);
            }
            Some(After::Terminal { terminal_id, offset }) => {
                let out = self.out.clone();
                if let Some(a) = self.terminals.get_mut(&terminal_id) {
                    a.start(offset, move |o| {
                        let out = out.clone();
                        async move {
                            let n = Notification::new(m::N_TERMINAL_OUTPUT, serde_json::to_value(o).unwrap());
                            out.send(Message::Notification(n).to_json()).await.is_ok()
                        }
                    });
                }
            }
            Some(After::Browser { tab_id }) => {
                let out = self.out.clone();
                if let Some(a) = self.browser_tabs.get_mut(&tab_id) {
                    a.start(move |f| {
                        let out = out.clone();
                        async move {
                            let n = Notification::new(m::N_BROWSER_FRAME, serde_json::to_value(f).unwrap());
                            out.send(Message::Notification(n).to_json()).await.is_ok()
                        }
                    });
                }
            }
            None => {}
        }
    }

    fn watch_sessions(&mut self, workspace_id: Option<String>) {
        let mut rx = self.host.ctx.bus.subscribe();
        let out = self.out.clone();
        self.watchers.push(tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(BusMsg::SessionChanged(s)) => {
                        if workspace_id
                            .as_ref()
                            .map(|w| *w == s.workspace_id)
                            .unwrap_or(true)
                        {
                            let n = Notification::new(
                                m::N_SESSION_CHANGED,
                                serde_json::to_value(&s).unwrap(),
                            );
                            if out.send(Message::Notification(n).to_json()).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        }));
    }
}

/// Paces `session.delta` for one connection whose client acknowledges them
/// (protocol 33). Per session: how many deltas are on their way to the
/// client. While any are, later chunks are merged on the host instead of
/// queued behind them, so a slow link gets one current batch per round trip
/// rather than a growing backlog of stale text. Durable events are never
/// held or dropped: only this ephemeral text is.
#[derive(Default)]
struct DeltaGate {
    in_flight: std::sync::Mutex<HashMap<String, u32>>,
    changed: tokio::sync::Notify,
}

/// A client that stops acknowledging (a bug, a lost ack) must not freeze the
/// text: after this long the next batch goes anyway.
const DELTA_ACK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Merged text waiting for an ack is bounded: past this the oldest is dropped
/// (the coalesced event that follows carries the whole message anyway).
const DELTA_HELD_MAX: usize = 256 * 1024;

impl DeltaGate {
    fn ack(&self, session_id: &str) {
        let mut m = self.in_flight.lock().unwrap();
        // Acks for sessions with nothing in flight are ignored, so a client
        // cannot grow this map: entries exist only for live subscriptions.
        if let Some(n) = m.get_mut(session_id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.changed.notify_waiters();
            }
        }
    }
    fn clear(&self, session_id: &str) -> bool {
        self.in_flight.lock().unwrap().get(session_id).copied().unwrap_or(0) == 0
    }
    fn sent(&self, session_id: &str, n: u32) {
        self.in_flight.lock().unwrap().insert(session_id.to_string(), n);
    }
    fn forget(&self, session_id: &str) {
        self.in_flight.lock().unwrap().remove(session_id);
    }
}

/// Streaming text held back for a paced client, merged by stream.
#[derive(Default)]
struct HeldDeltas {
    held: VecDeque<SessionDelta>,
    bytes: usize,
}

impl HeldDeltas {
    fn push(&mut self, d: SessionDelta) {
        self.bytes += d.text.len();
        match self.held.back_mut() {
            Some(last) if last.kind == d.kind && last.side_id == d.side_id => last.text.push_str(&d.text),
            _ => self.held.push_back(d),
        }
        while self.bytes > DELTA_HELD_MAX && self.held.len() > 1 {
            if let Some(old) = self.held.pop_front() {
                self.bytes -= old.text.len();
            }
        }
    }
    /// A stored event supersedes the streaming text before it, exactly as
    /// clients clear theirs: sending that text after the event would show a
    /// finished message as still being written.
    fn superseded_by(&mut self, e: &Event) {
        match e.kind {
            EventType::AgentMessage
            | EventType::AgentThought
            | EventType::ToolCall
            | EventType::TurnEnd
            | EventType::SessionRewound => self.held.retain(|d| d.side_id.is_some()),
            EventType::SideMessage | EventType::SideEnd => {
                let side = e.payload["side_id"].as_str();
                self.held.retain(|d| d.side_id.as_deref() != side || side.is_none());
            }
            _ => return,
        }
        self.bytes = self.held.iter().map(|d| d.text.len()).sum();
    }
    fn take(&mut self) -> Vec<SessionDelta> {
        self.bytes = 0;
        self.held.drain(..).collect()
    }
    fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

/// Replay stored events after `after_seq`, then stream live ones, with no
/// gaps and no duplicates: subscribe to the bus first, read the store, then
/// forward only events newer than the last one sent, re-reading the store
/// whenever a gap appears or the bus overflows. Streaming text goes as it
/// comes, or, with a `gate`, one acknowledged batch at a time.
fn spawn_subscription(
    host: Arc<Host>,
    out: mpsc::Sender<String>,
    session_id: String,
    after_seq: i64,
    gate: Option<Arc<DeltaGate>>,
) -> JoinHandle<()> {
    /// Removes the session from the gate when the subscription ends.
    struct Forget(Option<Arc<DeltaGate>>, String);
    impl Drop for Forget {
        fn drop(&mut self) {
            if let Some(g) = &self.0 {
                g.forget(&self.1);
            }
        }
    }
    let mut rx = host.ctx.bus.subscribe();
    tokio::spawn(async move {
        let _forget = Forget(gate.clone(), session_id.clone());
        let send_event = |e: &Event| {
            Message::Notification(Notification::new(
                m::N_EVENT,
                serde_json::to_value(e).unwrap(),
            ))
            .to_json()
        };
        let send_delta = |d: &SessionDelta| {
            Message::Notification(Notification::new(m::N_SESSION_DELTA, serde_json::to_value(d).unwrap())).to_json()
        };
        let mut last = after_seq;
        let mut held = HeldDeltas::default();
        let mut sent_at = tokio::time::Instant::now();
        // Replay in pages.
        macro_rules! catch_up {
            () => {
                loop {
                    let page = match host.ctx.store.events_after(&session_id, last, 500) {
                        Ok(p) => p,
                        Err(_) => break,
                    };
                    let n = page.len();
                    for e in &page {
                        held.superseded_by(e);
                        if out.send(send_event(e)).await.is_err() {
                            return;
                        }
                        last = e.seq;
                    }
                    if n < 500 {
                        break;
                    }
                }
            };
        }
        catch_up!();
        loop {
            // With text held: wake when the client acknowledges, or after
            // DELTA_ACK_WAIT. Registered before the check, so no ack is missed.
            let acked = gate.as_ref().map(|g| g.changed.notified());
            tokio::pin!(acked);
            if let Some(g) = &gate {
                if !held.is_empty() && (g.clear(&session_id) || sent_at.elapsed() >= DELTA_ACK_WAIT) {
                    let batch = held.take();
                    g.sent(&session_id, batch.len() as u32);
                    sent_at = tokio::time::Instant::now();
                    for d in &batch {
                        if out.send(send_delta(d)).await.is_err() {
                            return;
                        }
                    }
                    continue;
                }
            }
            let waiting = gate.is_some() && !held.is_empty();
            let msg = tokio::select! {
                m = rx.recv() => m,
                _ = async { acked.as_pin_mut().unwrap().await }, if waiting => continue,
                _ = tokio::time::sleep_until(sent_at + DELTA_ACK_WAIT), if waiting => continue,
            };
            match msg {
                Ok(BusMsg::Event(e)) if e.session_id == session_id => {
                    if e.seq == last + 1 {
                        held.superseded_by(&e);
                        if out.send(send_event(&e)).await.is_err() {
                            return;
                        }
                        last = e.seq;
                    } else if e.seq > last + 1 {
                        catch_up!();
                    }
                }
                Ok(BusMsg::Delta(d)) if d.session_id == session_id => {
                    if gate.is_some() {
                        held.push(d);
                    } else if out.send(send_delta(&d)).await.is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => catch_up!(),
                Err(broadcast::error::RecvError::Closed) => return,
                _ => {}
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

/// One extra host for a workspace's network, as it is kept: a name (`api.example.com`), or
/// `*.example.com` for every subdomain of a name, either with `:port` for that port alone.
/// What was typed may be a pasted address: its scheme, its path and the case of its letters
/// are dropped. `*` alone is refused (that is the Open web preset, not a host).
fn custom_host(raw: &str) -> Result<String, RpcError> {
    let refuse = || {
        RpcError::invalid_params(format!(
            "invalid host {:?}: use a name like api.example.com, or *.example.com for every subdomain",
            raw.trim()
        ))
    };
    let mut h = raw.trim().to_ascii_lowercase();
    if let Some((scheme, rest)) = h.split_once("://") {
        if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return Err(refuse());
        }
        h = rest.to_string();
    }
    if let Some(end) = h.find(['/', '?', '#']) {
        h.truncate(end);
    }
    let chars_ok = h
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '*' | ':' | '_'));
    if h.is_empty() || h.len() >= 254 || !chars_ok {
        return Err(refuse());
    }
    // `name:port`, read as the proxy reads it; anything else with a colon is an address.
    let (name, port) = match h.rsplit_once(':') {
        Some((n, p)) if !n.contains(':') => (n, Some(p)),
        _ => (h.as_str(), None),
    };
    if port.is_some_and(|p| !p.chars().all(|c| c.is_ascii_digit()) || p.parse::<u16>().map_or(true, |n| n == 0)) {
        return Err(refuse());
    }
    let name = name.trim_end_matches('.');
    // A wildcard stands for whole labels at the front, once: `*.example.com`.
    let base = name.strip_prefix("*.").unwrap_or(name);
    let wild = base.len() != name.len();
    if base.contains('*') || (wild && base.contains(':')) || (!base.contains(':') && base.split('.').any(str::is_empty)) {
        return Err(refuse());
    }
    Ok(match port {
        Some(p) => format!("{name}:{p}"),
        None => name.to_string(),
    })
}

/// One host a session may reach (`session.allow_host`): a name, as the proxy
/// would have asked about it. No wildcards and no addresses: answering a
/// question is not writing a policy.
fn session_host(raw: &str) -> Result<String, RpcError> {
    let h = custom_host(raw)?;
    if h.contains('*') || h.contains(':') || h.parse::<std::net::IpAddr>().is_ok() {
        return Err(RpcError::invalid_params(format!(
            "invalid host {:?}: give one name, like api.example.com, and the port apart",
            raw.trim()
        )));
    }
    Ok(h)
}

/// A workspace's extra hosts as they are kept (see [`custom_host`]), each once.
fn custom_hosts(raw: &[String]) -> Result<Vec<String>, RpcError> {
    let mut hosts: Vec<String> = vec![];
    for r in raw {
        let h = custom_host(r)?;
        if !hosts.contains(&h) {
            hosts.push(h);
        }
    }
    Ok(hosts)
}

/// Add a folder as a workspace, after every check (also used by `project.create`).
pub fn workspace_add(h: &Host, p: WorkspaceAddParams) -> Result<Workspace, RpcError> {
    let raw = PathBuf::from(&p.path);
    if !raw.is_absolute() {
        return Err(RpcError::invalid_params("path must be absolute"));
    }
    let path = std::fs::canonicalize(&raw)
        .map_err(|e| RpcError::invalid_params(format!("{}: {e}", raw.display())))?;
    if !path.is_dir() {
        return Err(RpcError::invalid_params("path is not a folder"));
    }
    let home = std::fs::canonicalize(&h.ctx.cfg.home_dir).unwrap_or(h.ctx.cfg.home_dir.clone());
    if path == Path::new("/") || path == home {
        return Err(RpcError::invalid_params(
            "refusing to use / or your home folder as a workspace; pick a project folder",
        ));
    }
    for protected in [
        &h.ctx.cfg.data_dir,
        &h.ctx.cfg.runtime_dir,
        &h.ctx.cfg.scratch_dir(),
        &h.ctx.cfg.session_tools_dir(),
        &h.ctx.cfg.worktrees_dir(),
    ] {
        let prot = std::fs::canonicalize(protected).unwrap_or(protected.clone());
        if path.starts_with(&prot) || prot.starts_with(&path) {
            return Err(RpcError::invalid_params(
                "a workspace may not contain or be inside the host's own data",
            ));
        }
    }
    for secret in crate::sandbox::SECRET_DIRS {
        if path.starts_with(home.join(secret)) {
            return Err(RpcError::invalid_params(format!(
                "refusing to use a secrets folder (~/{secret}) as a workspace"
            )));
        }
    }
    for dir in crate::profiles::folders(h) {
        if crate::profiles::overlaps(&path, &dir) {
            return Err(RpcError::invalid_params(format!(
                "a workspace may not contain or be inside an agent profile's config folder ({})",
                dir.display()
            )));
        }
    }
    let path_s = path.display().to_string();
    if h.ctx
        .store
        .workspace_by_path(&path_s)
        .map_err(internal)?
        .is_some()
    {
        return Err(RpcError::invalid_state(
            "this folder is already a workspace",
        ));
    }
    let mut network = p.network.unwrap_or_default();
    network.custom_hosts = custom_hosts(&network.custom_hosts)?;
    let kind = p.kind.unwrap_or(if path.join(".git").exists() {
        WorkspaceKind::Repo
    } else {
        WorkspaceKind::Folder
    });
    let w = Workspace {
        workspace_id: crate::util::new_id("ws"),
        name: p.name.unwrap_or_else(|| {
            path.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or(path_s.clone())
        }),
        path: path_s,
        kind,
        network,
        // Connectors are explicitly configured per workspace: new workspaces start with none.
        connectors: vec![],
        // All approved skills are available to new workspaces by default (those with
        // `everywhere` on already apply without a per-workspace entry).
        skills: WorkspaceSkills {
            enabled: h
                .ctx
                .store
                .skill_list()
                .map_err(internal)?
                .into_iter()
                .filter(|s| !s.everywhere)
                .map(|s| s.skill_id)
                .collect(),
            project: true,
        },
        memory: Default::default(),
        created_at: now_ms(),
        default_agent: None,
        default_profile_id: None,
    };
    h.ctx.store.workspace_insert(&w).map_err(internal)?;
    Ok(w)
}

fn workspace_set_default_agent(
    h: &Host,
    p: WorkspaceDefaultAgentParams,
) -> Result<Workspace, RpcError> {
    h.ctx
        .store
        .workspace_get(&p.workspace_id)
        .map_err(internal)?
        .ok_or_else(|| RpcError::not_found("no such workspace"))?;
    let profile = match (p.agent, p.profile_id.as_deref()) {
        (None, _) => None,
        (Some(a), Some(id)) if id != a.as_str() => {
            let prof = h
                .ctx
                .store
                .profile_get(id)
                .map_err(internal)?
                .ok_or_else(|| RpcError::not_found(format!("no agent profile {id}")))?;
            if prof.agent != a {
                return Err(RpcError::invalid_params(format!(
                    "profile {} is not a {} profile",
                    prof.name,
                    a.display_name()
                )));
            }
            Some(prof.profile_id)
        }
        _ => None,
    };
    h.ctx
        .store
        .workspace_set_default_agent(&p.workspace_id, p.agent, profile.as_deref())
        .map_err(internal)?;
    h.ctx
        .store
        .workspace_get(&p.workspace_id)
        .map_err(internal)?
        .ok_or_else(|| RpcError::not_found("no such workspace"))
}

pub fn workspace_update(h: &Host, p: WorkspaceUpdateParams) -> Result<Workspace, RpcError> {
    let mut w = h
        .ctx
        .store
        .workspace_get(&p.workspace_id)
        .map_err(internal)?
        .ok_or_else(|| RpcError::not_found("no such workspace"))?;
    if let Some(n) = p.name {
        w.name = n;
    }
    if let Some(mut net) = p.network {
        net.custom_hosts = custom_hosts(&net.custom_hosts)?;
        w.network = net;
    }
    if let Some(host) = p.add_custom_host {
        let host = custom_host(&host)?;
        if !w.network.custom_hosts.contains(&host) {
            w.network.custom_hosts.push(host);
        }
    }
    if let Some(c) = p.connectors {
        for id in &c {
            if h.ctx.store.connector_get(id).map_err(internal)?.is_none() {
                return Err(RpcError::not_found(format!("no connector {id}")));
            }
        }
        w.connectors = c;
    }
    if let Some(ids) = p.skills {
        crate::skills::check_enabled(&h.ctx, &ids)?;
        w.skills.enabled = ids;
    }
    if let Some(on) = p.project_skills {
        w.skills.project = on;
    }
    if let Some(on) = p.memory {
        w.memory.enabled = on;
    }
    if let Some(on) = p.memory_auto_consolidate {
        w.memory.auto_consolidate = on;
    }
    h.ctx.store.workspace_update(&w).map_err(internal)?;
    Ok(w)
}

fn default_pin_excerpt(ev: &Event) -> String {
    let p = &ev.payload;
    if let Some(t) = p["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return t.to_string();
    }
    if let Some(title) = p["title"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        let mut out = title.to_string();
        if let Some(sum) = p["summary"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.push_str("\n\n");
            out.push_str(sum);
        }
        if let Some(label) = p["option_label"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.push_str("\n\nChosen: ");
            out.push_str(label);
        }
        return out;
    }
    if let Some(label) = p["option_label"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return label.to_string();
    }
    String::new()
}

fn derive_pin_title(excerpt: &str, kind: EventType) -> String {
    for raw in excerpt.lines() {
        let mut line = raw.trim();
        if line.is_empty() || line.starts_with("```") || line.starts_with("~~~") {
            continue;
        }
        line = line.trim_start_matches(['#', '>', ' ', '\t']);
        if let Some(rest) = line.strip_prefix("- [ ] ").or_else(|| line.strip_prefix("- [x] ")).or_else(|| line.strip_prefix("- [X] ")) {
            line = rest;
        } else if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            line = rest;
        }
        let cleaned = line.replace("**", "").replace("__", "").replace('`', "");
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() {
            return crate::util::truncate(cleaned, 72).0;
        }
    }
    match kind {
        EventType::Prompt => "Pinned prompt".to_string(),
        EventType::DecisionRequested | EventType::DecisionResolved => "Pinned choice".to_string(),
        _ => "Pinned message".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::host_allowed;

    #[test]
    fn a_wildcard_host_allows_every_subdomain_and_nothing_else() {
        let kept = custom_host("*.TryHackMe.site").unwrap();
        assert_eq!(kept, "*.tryhackme.site");
        let profile = NetworkProfile { presets: vec![], custom_hosts: vec![kept] };
        let allowed = crate::sandbox::profile_hosts(&profile);
        for (host, port) in [("staging.tryhackme.site", 443), ("a.b.tryhackme.site", 80), ("WWW.tryhackme.site.", 443)] {
            assert!(host_allowed(&allowed, host, port), "{host}:{port}");
            assert!(profile.names(host, port), "{host}:{port}");
        }
        // Not the name itself, a name that only ends the same, or one that only starts so.
        for host in ["tryhackme.site", "eviltryhackme.site", "tryhackme.site.evil.example", "staging.tryhackme.site.evil.example", "site"] {
            assert!(!host_allowed(&allowed, host, 443), "{host}");
            assert!(!profile.names(host, 443), "{host}");
        }
    }

    #[test]
    fn a_wildcard_with_a_port_allows_that_port_alone() {
        let allowed = vec![custom_host("*.example.com:8443").unwrap()];
        assert!(host_allowed(&allowed, "api.example.com", 8443));
        assert!(!host_allowed(&allowed, "api.example.com", 443));
        // A port that is no port never meant "every port".
        assert!(!host_allowed(&["example.com:99999".to_string()], "example.com", 443));
        assert!(!host_allowed(&["example.com:".to_string()], "example.com", 443));
    }

    #[test]
    fn a_pasted_address_is_kept_as_its_host() {
        for (typed, kept) in [
            ("  Example.org ", "example.org"),
            ("https://*.tryhackme.site/", "*.tryhackme.site"),
            ("https://staging.tryhackme.site/rooms?id=1#top", "staging.tryhackme.site"),
            ("http://localhost.example.com:8080/x", "localhost.example.com:8080"),
            ("example.org.", "example.org"),
            ("*.example.org:443", "*.example.org:443"),
            ("my_bucket.s3.amazonaws.com", "my_bucket.s3.amazonaws.com"),
            ("127.0.0.1", "127.0.0.1"),
            ("fe80::1", "fe80::1"),
        ] {
            assert_eq!(custom_host(typed).unwrap(), kept, "{typed}");
        }
        assert_eq!(
            custom_hosts(&["A.example".into(), "https://a.example/".into(), "*.a.example".into()]).unwrap(),
            vec!["a.example", "*.a.example"]
        );
    }

    #[test]
    fn what_is_not_a_host_or_a_leading_wildcard_is_refused() {
        for typed in [
            "", " ", "*", "*.", "*.:443", ".", "..", "a..b", ".example.com", "*example.com", "api.*.example.com", "*.*.example.com", "**.example.com", "example.*",
            "example.com:0", "example.com:99999", "example.com:", "example.com:https", "user@example.com", "exa mple.com", "://example.com", "https://", "*://example.com",
            "*.fe80::1",
        ] {
            assert!(custom_host(typed).is_err(), "{typed:?} was kept as {:?}", custom_host(typed));
        }
        assert!(custom_host(&"a".repeat(254)).is_err());
        assert!(custom_hosts(&["ok.example".into(), "*".into()]).is_err());
    }
}

#[cfg(test)]
mod delta_pacing_tests {
    use super::*;

    fn d(kind: EventType, side: Option<&str>, text: &str) -> SessionDelta {
        SessionDelta { session_id: "s".into(), kind, text: text.into(), side_id: side.map(str::to_string) }
    }
    fn ev(kind: EventType, payload: Value) -> Event {
        Event { session_id: "s".into(), seq: 1, kind, payload, ts: 0 }
    }

    #[test]
    fn held_text_merges_per_stream_and_keeps_order() {
        let mut h = HeldDeltas::default();
        h.push(d(EventType::AgentThought, None, "th"));
        h.push(d(EventType::AgentThought, None, "ink"));
        h.push(d(EventType::AgentMessage, None, "he"));
        h.push(d(EventType::AgentMessage, None, "llo"));
        let out = h.take();
        assert_eq!(out.iter().map(|d| d.text.as_str()).collect::<Vec<_>>(), ["think", "hello"]);
        assert!(h.is_empty());
    }

    #[test]
    fn a_stored_event_drops_the_text_it_supersedes() {
        let mut h = HeldDeltas::default();
        h.push(d(EventType::AgentMessage, None, "main"));
        h.push(d(EventType::SideMessage, Some("side_1"), "one"));
        h.push(d(EventType::SideMessage, Some("side_2"), "two"));
        // The finished main message: side conversations keep streaming.
        h.superseded_by(&ev(EventType::AgentMessage, json!({"text": "main"})));
        // One side conversation's finished answer: only its text goes.
        h.superseded_by(&ev(EventType::SideMessage, json!({"side_id": "side_1"})));
        let out = h.take();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].side_id.as_deref(), Some("side_2"));
        // Events that end no stream leave held text alone.
        h.push(d(EventType::AgentMessage, None, "x"));
        h.superseded_by(&ev(EventType::SessionState, json!({"state": "running"})));
        assert!(!h.is_empty());
    }

    #[test]
    fn held_text_is_bounded() {
        let mut h = HeldDeltas::default();
        let big = "x".repeat(DELTA_HELD_MAX / 2 + 1);
        h.push(d(EventType::AgentThought, None, &big));
        h.push(d(EventType::AgentMessage, None, &big));
        h.push(d(EventType::AgentThought, None, &big));
        assert!(h.bytes <= DELTA_HELD_MAX + big.len());
        assert!(h.held.len() < 3);
    }

    #[test]
    fn acks_only_count_for_sessions_with_text_in_flight() {
        let g = DeltaGate::default();
        g.ack("unknown");
        assert!(g.in_flight.lock().unwrap().is_empty());
        g.sent("s", 2);
        assert!(!g.clear("s"));
        g.ack("s");
        assert!(!g.clear("s"));
        g.ack("s");
        g.ack("s");
        assert!(g.clear("s"));
    }
}
