//! Agent-facing HTTP/MCP server over the gateway Unix socket.

use super::*;

/// How often the gateway checks its socket file is still its own.
const SOCKET_CHECK: Duration = Duration::from_secs(2);

/// Bind the gateway's socket, owner-only, replacing a stale file. Returns the
/// listener and the file's inode, to notice later if the file is replaced.
fn bind_gateway_socket(socket: &std::path::Path) -> Result<(UnixListener, u64)> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if socket.symlink_metadata().is_ok() {
        std::fs::remove_file(socket)?;
    }
    let listener = UnixListener::bind(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    let ino = std::fs::metadata(socket)?.ino();
    Ok((listener, ino))
}


impl Gateway {
    pub async fn start(
        ctx: Arc<Ctx>,
        secrets: Arc<dyn SecretStore>,
        sessions: &Arc<SessionManager>,
        browsers: Arc<crate::browser::Browsers>,
    ) -> Result<Arc<Gateway>> {
        let socket = ctx.cfg.runtime_dir.join("gw.sock");
        let (mut listener, mut bound) = bind_gateway_socket(&socket)?;
        let (refresh_tx, refresh_rx) = tokio::sync::mpsc::unbounded_channel();
        let gw = Arc::new(Gateway {
            ctx,
            secrets,
            sessions: Arc::downgrade(sessions),
            socket,
            regs: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            decisions: Mutex::new(HashMap::new()),
            waiting: Mutex::new(HashMap::new()),
            remotes: Mutex::new(HashMap::new()),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .user_agent(concat!("agenthost/", env!("CARGO_PKG_VERSION")))
                .build()?,
            oauth: Mutex::new(HashMap::new()),
            install_lock: tokio::sync::Mutex::new(()),
            renamed: Mutex::new(HashMap::new()),
            browsers,
            browser_ok: Mutex::new(Default::default()),
            refresh_asked: Mutex::new(HashMap::new()),
            refresh_tx,
            token_locks: Mutex::new(HashMap::new()),
            automations: Default::default(),
        });
        gw.spawn_tool_refresh(refresh_rx);
        // Icons for connectors added before the host fetched them.
        let g = gw.clone();
        tokio::spawn(async move {
            for c in g.ctx.store.connector_list().unwrap_or_default() {
                if c.icon.is_none() {
                    g.fetch_connector_icon(&c.connector_id, &c.url).await;
                }
            }
        });
        let g = gw.clone();
        tokio::spawn(async move {
            let mut check = tokio::time::interval(SOCKET_CHECK);
            check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let accepted = tokio::select! {
                    r = listener.accept() => r,
                    _ = check.tick() => {
                        if let Some((l, b)) = g.reclaim_socket(bound) {
                            (listener, bound) = (l, b);
                        }
                        continue;
                    }
                };
                // A failed accept (out of file descriptors, say) must not end
                // the loop: every session's MCP tools go through here.
                let stream = match accepted {
                    Ok((s, _)) => s,
                    Err(e) => {
                        tracing::warn!("MCP gateway accept failed: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let g = g.clone();
                tokio::spawn(async move {
                    let io = hyper_util::rt::TokioIo::new(stream);
                    let svc = hyper::service::service_fn(move |req| {
                        let g = g.clone();
                        async move { Ok::<_, std::convert::Infallible>(g.route(req).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, svc)
                        .await;
                });
            }
        });
        Ok(gw)
    }

    /// Listen again if the socket file is no longer ours and nobody else
    /// answers on it: removed, or replaced by a process that has since exited
    /// (a second host that started and gave up). Agents only find the
    /// gateway through this file, so without it every session's MCP tools
    /// are gone (Claude Code reports the server as needing authentication).
    fn reclaim_socket(&self, bound: u64) -> Option<(UnixListener, u64)> {
        use std::os::unix::fs::MetadataExt;
        match std::fs::metadata(&self.socket) {
            Ok(m) if m.ino() == bound => return None,
            // Another live process serves it; leave it alone.
            Ok(_) if std::os::unix::net::UnixStream::connect(&self.socket).is_ok() => return None,
            _ => {}
        }
        match bind_gateway_socket(&self.socket) {
            Ok(x) => {
                tracing::warn!(socket = %self.socket.display(), "MCP gateway socket was removed or replaced; listening again");
                Some(x)
            }
            Err(e) => {
                tracing::warn!(socket = %self.socket.display(), "MCP gateway socket is gone and can't be bound again: {e}");
                None
            }
        }
    }

    // -----------------------------------------------------------------------
    // Agent-facing MCP server
    // -----------------------------------------------------------------------

    /// A session's model gateway requests (`/s/<token>/ai/…`, see
    /// [`crate::model_gateways`]), else its MCP requests.
    async fn route(self: &Arc<Self>, req: Request<hyper::body::Incoming>) -> Response<crate::model_gateways::Body> {
        let target = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
        if let Some((token, kind, rest)) = crate::model_gateways::split_route(&target) {
            use crate::model_gateways::error;
            let session = self.regs.lock().unwrap().get(token).map(|r| r.session_id.clone());
            let Some(session_id) = session else {
                return error(StatusCode::NOT_FOUND, "unknown session");
            };
            let Some(kind) = ModelGatewayKind::parse(kind) else {
                return error(StatusCode::NOT_FOUND, "no such model gateway");
            };
            let agent = match self.ctx.store.session_get(&session_id) {
                Ok(Some(s)) => s.agent,
                _ => return error(StatusCode::NOT_FOUND, "unknown session"),
            };
            return self.ctx.models.forward(&session_id, agent, kind, rest, req).await;
        }
        self.serve(req).await.map(|b| b.map_err(|e| match e {}).boxed_unsync())
    }

    async fn serve(self: &Arc<Self>, req: Request<hyper::body::Incoming>) -> Response<Full<Bytes>> {
        let resp = |status: StatusCode, body: Value| {
            Response::builder()
                .status(status)
                .header("content-type", "application/json")
                .body(Full::new(Bytes::from(body.to_string())))
                .unwrap()
        };
        let path = req.uri().path().to_string();
        let token = path
            .strip_prefix("/s/")
            .and_then(|r| r.strip_suffix("/mcp"))
            .unwrap_or("")
            .to_string();
        let reg = self
            .regs
            .lock()
            .unwrap()
            .get(&token)
            .map(|r| (r.session_id.clone(), r.workspace_id.clone()));
        let Some((session_id, workspace_id)) = reg else {
            return resp(StatusCode::NOT_FOUND, json!({"error": "unknown session"}));
        };
        match *req.method() {
            hyper::Method::POST => {}
            hyper::Method::DELETE => return resp(StatusCode::OK, json!({})),
            _ => {
                return Response::builder()
                    .status(StatusCode::METHOD_NOT_ALLOWED)
                    .header("allow", "POST, DELETE")
                    .body(Full::new(Bytes::new()))
                    .unwrap();
            }
        }
        let body = match Limited::new(req.into_body(), 4 * 1024 * 1024).collect().await {
            Ok(b) => b.to_bytes(),
            Err(e) if e.downcast_ref::<LengthLimitError>().is_some() => {
                return resp(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error": "request too large"}),
                );
            }
            Err(_) => return resp(StatusCode::BAD_REQUEST, json!({"error": "bad body"})),
        };
        let msg: Value = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => {
                return resp(
                    StatusCode::BAD_REQUEST,
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":e.to_string()}}),
                )
            }
        };
        let batch = msg.is_array();
        let msgs: Vec<Value> = if batch {
            msg.as_array().cloned().unwrap_or_default()
        } else {
            vec![msg]
        };
        let mut out = vec![];
        for m in msgs {
            if let Some(r) = self.handle_mcp(&session_id, &workspace_id, m).await {
                out.push(r);
            }
        }
        if out.is_empty() {
            return Response::builder()
                .status(StatusCode::ACCEPTED)
                .body(Full::new(Bytes::new()))
                .unwrap();
        }
        let body = if batch {
            Value::Array(out)
        } else {
            out.pop().unwrap()
        };
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .header(
                "mcp-session-id",
                format!("ah-{}", &token[..8.min(token.len())]),
            )
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    }

    async fn handle_mcp(
        self: &Arc<Self>,
        session_id: &str,
        workspace_id: &str,
        msg: Value,
    ) -> Option<Value> {
        let id = msg.get("id").cloned().filter(|v| !v.is_null());
        let method = msg["method"].as_str().unwrap_or_default().to_string();
        let id = id?; // notifications get no response
        let result: Result<Value, (i64, String)> = match method.as_str() {
            "initialize" => {
                let mut instructions = String::from("Tools from the connectors enabled for this workspace (named <connector>__<tool>), plus agenthost__install_tool, which installs a command-line tool on the user's computer after they approve it, and agenthost__browser_* tools for testing in a real browser (this workspace's, signed in as the user) when one is installed.");
                if self.memory_on(workspace_id) {
                    instructions.push_str(memory_tools::INSTRUCTIONS);
                }
                if self.may_defer_tools(session_id, workspace_id) {
                    instructions.push_str(" Oversized or overflow connector tools may be deferred behind agenthost__tool_schema and agenthost__call_tool.");
                }
                Ok(json!({
                    "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or(MCP_PROTOCOL),
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "agenthost", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": instructions
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => {
                let mut builtins: Vec<Value> = self.builtin_tools();
                if self.memory_on(workspace_id) {
                    builtins.extend(memory_tools::memory_tool_defs());
                }
                let connectors: Vec<(McpDeliveryMode, Value)> = self
                    .list_tools(workspace_id)
                    .into_iter()
                    .map(|(c, _, def)| (c.delivery_mode, def))
                    .collect();
                let policy = overflow_tools::deferral_policy(&self.ctx.store);
                let agent = self.session_agent(session_id);
                let tools = overflow_tools::pack_tools_harness_aware(
                    agent,
                    builtins,
                    connectors,
                    &policy,
                    self.ctx.cfg.mcp_tool_budget_override,
                );
                Ok(json!({"tools": tools}))
            }
            "tools/call" => {
                let name = msg["params"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
                Ok(self.call_tool(session_id, workspace_id, &name, args).await)
            }
            "resources/list" => Ok(json!({"resources": []})),
            "prompts/list" => Ok(json!({"prompts": []})),
            other => Err((-32601, format!("method not found: {other}"))),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        })
    }

    /// Enabled connectors for a workspace, with slugs.
    fn enabled_connectors(&self, workspace_id: &str) -> Vec<(String, ConnectorRow)> {
        let Ok(Some(ws)) = self.ctx.store.workspace_get(workspace_id) else {
            return vec![];
        };
        let mut out: Vec<(String, ConnectorRow)> = vec![];
        for cid in ws.connectors {
            if let Ok(Some(c)) = self.ctx.store.connector_get(&cid) {
                if !c.enabled {
                    continue;
                }
                let mut s = slug(&c.name);
                // "agenthost" is the host's own tools.
                if s == BUILTIN_CONNECTOR_ID || out.iter().any(|(o, _)| *o == s) {
                    s = format!(
                        "{s}_{}",
                        &c.connector_id[c.connector_id.len().saturating_sub(4)..]
                    );
                }
                out.push((s, c));
            }
        }
        out
    }

    /// (connector, tool, definition as exposed) for every listed tool.
    pub(super) fn list_tools(&self, workspace_id: &str) -> Vec<(ConnectorRow, RawTool, Value)> {
        let mut out = vec![];
        for (s, c) in self.enabled_connectors(workspace_id) {
            let overrides = self
                .ctx
                .store
                .tool_policies(&c.connector_id)
                .unwrap_or_default();
            for t in &c.tools {
                let (policy, _) = c.effective_policy(t, &overrides);
                if policy == ToolPolicy::Disabled {
                    continue;
                }
                let mut def = if t.definition.is_object() {
                    t.definition.clone()
                } else {
                    json!({"inputSchema": {"type": "object"}})
                };
                def["name"] = json!(exposed_name(&s, &t.name));
                let desc = t.description.clone().unwrap_or_default();
                def["description"] = json!(format!("[{}] {}", c.name, desc).trim().to_string());
                out.push((c.clone(), t.clone(), def));
            }
        }
        out
    }

    pub(super) fn rate_limited(&self, session_id: &str) -> bool {
        let mut regs = self.regs.lock().unwrap();
        let Some(r) = regs.values_mut().find(|r| r.session_id == session_id) else {
            return true;
        };
        let now = Instant::now();
        while r
            .calls
            .front()
            .map(|t| now.duration_since(*t) > Duration::from_secs(60))
            .unwrap_or(false)
        {
            r.calls.pop_front();
        }
        if r.calls.len() >= RATE_LIMIT {
            return true;
        }
        r.calls.push_back(now);
        false
    }

    pub(super) async fn call_tool(
        self: &Arc<Self>,
        session_id: &str,
        workspace_id: &str,
        name: &str,
        args: Value,
    ) -> Value {
        if name == INSTALL_TOOL {
            return self.install_tool(session_id, args).await;
        }
        if name == PR_TOOL {
            return self.pr_tool(session_id, args).await;
        }
        if name == RUN_COMMAND_TOOL {
            return self.run_command(session_id, args).await;
        }
        if name == automation_tools::CREATE_AUTOMATION_TOOL {
            return self.create_automation(session_id, args).await;
        }
        if name == SEND_FILE_TOOL {
            return self.send_file(session_id, args).await;
        }
        if name == ASK_DECISION_TOOL {
            return self.ask_decision_tool(session_id, args).await;
        }
        if name == GIT_PUSH_TOOL || name == GIT_FETCH_TOOL {
            return self.git_tool(session_id, name == GIT_PUSH_TOOL, args).await;
        }
        if let Some(tool) = name.strip_prefix(BROWSER_TOOL_PREFIX) {
            return self.browser_tool(session_id, workspace_id, tool, args).await;
        }
        if name.starts_with(MEMORY_TOOL_PREFIX) {
            return self.memory_tool(session_id, workspace_id, name, args).await;
        }
        if name == TOOL_SCHEMA_TOOL {
            return self.tool_schema_tool(session_id, workspace_id, args);
        }
        if name == CALL_TOOL_TOOL {
            return self.call_deferred_tool(session_id, workspace_id, args).await;
        }
        self.call_connector_tool(session_id, workspace_id, name, args)
            .await
    }

    pub(super) fn resolve_connector_tool(
        &self,
        tools: Vec<(ConnectorRow, RawTool, Value)>,
        name: &str,
    ) -> Option<(ConnectorRow, RawTool, Value)> {
        if let Some(found) = tools.iter().find(|(_, _, d)| d["name"] == name).cloned() {
            return Some(found);
        }
        // Listed before its connector was renamed.
        let (prefix, tool) = name.split_once("__")?;
        let id = self.renamed.lock().unwrap().get(prefix).cloned()?;
        tools
            .into_iter()
            .find(|(c, t, _)| c.connector_id == id && t.name == tool)
    }

    pub(super) async fn call_connector_tool(
        self: &Arc<Self>,
        session_id: &str,
        workspace_id: &str,
        name: &str,
        args: Value,
    ) -> Value {
        let call_id = new_id("mcp");
        let tools = self.list_tools(workspace_id);
        let found = self.resolve_connector_tool(tools, name);
        let Some((conn, tool, _)) = found else {
            let _ = self.ctx.append(
                session_id,
                EventType::ToolCall,
                json!({"tool_call_id": call_id, "name": name, "arguments": args, "source": "mcp"}),
            );
            let msg = format!("unknown or disabled tool {name}");
            let _ = self.ctx.append(session_id, EventType::ToolResult, json!({"tool_call_id": call_id, "name": name, "status": "failed", "output": msg, "source": "mcp"}));
            return text_result(&msg, true);
        };
        let overrides = self
            .ctx
            .store
            .tool_policies(&conn.connector_id)
            .unwrap_or_default();
        let (policy, _) = conn.effective_policy(&tool, &overrides);
        let by_mode = AtomicBool::new(false);
        let _ = self.ctx.append(
            session_id,
            EventType::ToolCall,
            json!({
                "tool_call_id": call_id, "name": tool.name, "exposed_name": name, "arguments": args, "source": "mcp",
                "connector_id": conn.connector_id, "connector_name": conn.name, "tool_kind": tool.kind, "policy": policy
            }),
        );
        let finish = |status: &str, output: &str, raw_bytes: Option<usize>, sent_bytes: Option<usize>| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let mut payload = json!({
                "tool_call_id": call_id, "name": tool.name, "status": status, "output": out,
                "truncated": truncated, "source": "mcp", "connector_id": conn.connector_id
            });
            if let Some(rb) = raw_bytes {
                payload["raw_bytes"] = json!(rb);
            }
            if let Some(sb) = sent_bytes {
                payload["sent_bytes"] = json!(sb);
            }
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                marked(payload, &by_mode),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached", None, None);
            return text_result(
                "AgentOS: too many MCP calls this minute; try again shortly",
                true,
            );
        }
        if policy == ToolPolicy::Ask && self.mode_allows(session_id, Asked::Connector) {
            by_mode.store(true, Ordering::Relaxed);
            self.ctx.audit.log(
                "approval.by_mode",
                json!({"session_id": session_id, "connector_id": conn.connector_id, "tool": tool.name}),
            );
        } else if policy == ToolPolicy::Ask {
            let decision = self
                .await_approval(session_id, &conn.connector_id, &conn.name, &tool.name, &args, None)
                .await;
            if decision != ApprovalDecision::Approve {
                finish("denied", "the user denied this call", None, None);
                return text_result("The user denied this tool call.", true);
            }
        }
        match self
            .remote_call(
                &conn,
                "tools/call",
                json!({"name": tool.name, "arguments": args}),
            )
            .await
        {
            Ok(mut result) => {
                let is_error = result["isError"].as_bool().unwrap_or(false);
                let text = crate::acp::content_text(&result["content"]);
                let size = result.to_string().len();
                let sent_size = if size > RESULT_LIMIT {
                    let (t, _) = truncate(&text, RESULT_LIMIT - 1024);
                    result = text_result(
                        &format!("{t}\n[AgentOS: result truncated from {size} bytes]"),
                        is_error,
                    );
                    result.to_string().len()
                } else {
                    size
                };
                finish(
                    if is_error { "failed" } else { "completed" },
                    if text.is_empty() {
                        "(no text content)"
                    } else {
                        &text
                    },
                    Some(size),
                    Some(sent_size),
                );
                result
            }
            Err(e) => {
                finish("failed", &e.to_string(), None, None);
                text_result(
                    &format!("AgentOS: the connector {} failed: {e}", conn.name),
                    true,
                )
            }
        }
    }
}
