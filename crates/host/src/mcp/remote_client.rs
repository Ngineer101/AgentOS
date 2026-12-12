//! Remote streamable-HTTP MCP client and tool discovery.

use super::*;

/// One remote MCP session (the server's `Mcp-Session-Id`).
#[derive(Default, Clone)]
pub(super) struct RemoteSession {
    pub(super) session_id: Option<String>,
    pub(super) initialized: bool,
}

/// The remote server needs (new) authorization.
#[derive(Debug)]
pub struct NeedsSignIn;
impl std::fmt::Display for NeedsSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sign-in required")
    }
}
impl std::error::Error for NeedsSignIn {}


impl Gateway {
    // -----------------------------------------------------------------------
    // Remote MCP client (streamable HTTP)
    // -----------------------------------------------------------------------

    async fn auth_header(&self, c: &ConnectorRow) -> Result<Option<String>> {
        match c.auth {
            ConnectorAuth::None => Ok(None),
            ConnectorAuth::Bearer => {
                let t = self
                    .secrets
                    .get(&secret_name(&c.connector_id, "token"))?
                    .ok_or_else(|| anyhow!("no token stored"))?;
                Ok(Some(format!("Bearer {}", String::from_utf8_lossy(&t))))
            }
            ConnectorAuth::Oauth => {
                let name = secret_name(&c.connector_id, "oauth");
                let Some(raw) = self.secrets.get(&name)? else {
                    bail!(NeedsSignIn)
                };
                let mut tok: Value = serde_json::from_slice(&raw)?;
                let expiring = |tok: &Value| {
                    tok["expires_at"].as_i64().unwrap_or(i64::MAX) - 60_000 < now_ms()
                        && tok["refresh_token"].is_string()
                };
                if expiring(&tok) {
                    let lock = self.token_lock(&c.connector_id);
                    let _one = lock.lock().await;
                    // Another call may have refreshed it while this one waited.
                    if let Some(raw) = self.secrets.get(&name)? {
                        tok = serde_json::from_slice(&raw)?;
                    }
                    if expiring(&tok) {
                        tok = self.oauth_refresh(c, &tok).await?;
                    }
                }
                Ok(Some(format!(
                    "Bearer {}",
                    tok["access_token"].as_str().unwrap_or_default()
                )))
            }
        }
    }

    pub(super) fn token_lock(&self, connector_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.token_locks
            .lock()
            .unwrap()
            .entry(connector_id.to_string())
            .or_default()
            .clone()
    }

    pub(super) async fn post(
        &self,
        c: &ConnectorRow,
        body: &Value,
        session: Option<&str>,
        auth: Option<&str>,
    ) -> Result<(
        reqwest::StatusCode,
        Option<String>,
        Option<Value>,
        reqwest::header::HeaderMap,
    )> {
        let mut req = self
            .http
            .post(&c.url)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", MCP_PROTOCOL)
            .json(body);
        if let Some(s) = session {
            req = req.header("mcp-session-id", s);
        }
        if let Some(a) = auth {
            req = req.header("authorization", a);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("connect to {}", c.url))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let sid = headers
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let is_sse = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.starts_with("text/event-stream"))
            .unwrap_or(false);
        let text = resp.text().await.unwrap_or_default();
        let want_id = body.get("id").cloned();
        let value = if text.trim().is_empty() {
            None
        } else if is_sse {
            let mut found = None;
            for line in text.lines() {
                if let Some(d) = line.strip_prefix("data:") {
                    if let Ok(v) = serde_json::from_str::<Value>(d.trim()) {
                        if want_id.is_none() || v.get("id") == want_id.as_ref() {
                            found = Some(v);
                        }
                    }
                }
            }
            found
        } else {
            serde_json::from_str(&text).ok()
        };
        Ok((status, sid, value, headers))
    }

    fn remote_entry(&self, connector_id: &str) -> Arc<tokio::sync::Mutex<RemoteSession>> {
        self.remotes
            .lock()
            .unwrap()
            .entry(connector_id.to_string())
            .or_default()
            .clone()
    }

    /// One request to a connector, initializing (and re-initializing) its MCP session.
    pub(super) async fn remote_call(&self, c: &ConnectorRow, method: &str, params: Value) -> Result<Value> {
        for attempt in 0..2 {
            let auth = self.auth_header(c).await?;
            // Lock only this connector while initializing so a slow or hung
            // server never stalls calls to other connectors.
            let entry = self.remote_entry(&c.connector_id);
            let session_id = {
                let mut rs = entry.lock().await;
                if !rs.initialized {
                    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
                        "protocolVersion": MCP_PROTOCOL, "capabilities": {},
                        "clientInfo": {"name": "agenthost", "version": env!("CARGO_PKG_VERSION")}}});
                    let (status, sid, v, headers) =
                        self.post(c, &init, None, auth.as_deref()).await?;
                    if status == reqwest::StatusCode::UNAUTHORIZED {
                        drop(rs);
                        if attempt == 0
                            && c.auth == ConnectorAuth::Oauth
                            && self.force_refresh(c, auth.as_deref()).await.is_ok()
                        {
                            continue;
                        }
                        let _ = headers;
                        bail!(NeedsSignIn);
                    }
                    if !status.is_success() {
                        bail!("initialize failed: HTTP {status}");
                    }
                    if let Some(e) = v.as_ref().and_then(|v| v.get("error")) {
                        bail!("initialize failed: {e}");
                    }
                    rs.session_id = sid;
                    let _ = self
                        .post(
                            c,
                            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                            rs.session_id.as_deref(),
                            auth.as_deref(),
                        )
                        .await;
                    rs.initialized = true;
                }
                rs.session_id.clone()
            };
            let id = rand::random::<u32>() as i64;
            let body = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
            let (status, _, v, _) = self
                .post(c, &body, session_id.as_deref(), auth.as_deref())
                .await?;
            if status == reqwest::StatusCode::NOT_FOUND && session_id.is_some() && attempt == 0 {
                // The server forgot our session: start a new one (only reset if
                // another caller hasn't already re-initialized it).
                let mut rs = entry.lock().await;
                if rs.session_id == session_id {
                    *rs = RemoteSession::default();
                }
                drop(rs);
                // Usually a new deployment, which may bring different tools.
                self.tools_may_have_changed(&c.connector_id);
                continue;
            }
            if status == reqwest::StatusCode::UNAUTHORIZED {
                let mut rs = entry.lock().await;
                if rs.session_id == session_id {
                    *rs = RemoteSession::default();
                }
                drop(rs);
                if attempt == 0
                    && c.auth == ConnectorAuth::Oauth
                    && self.force_refresh(c, auth.as_deref()).await.is_ok()
                {
                    continue;
                }
                bail!(NeedsSignIn);
            }
            if !status.is_success() {
                bail!("HTTP {status}");
            }
            let v = v.ok_or_else(|| anyhow!("empty response"))?;
            if let Some(e) = v.get("error") {
                bail!("{}", e["message"].as_str().unwrap_or(&e.to_string()));
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
        bail!("connector request failed")
    }

    /// A connector's tools as its server lists them now, classified.
    pub(super) async fn fetch_tools(&self, c: &ConnectorRow) -> Result<Vec<RawTool>> {
        let mut tools = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(cur) => json!({"cursor": cur}),
                None => json!({}),
            };
            let r = self.remote_call(c, "tools/list", params).await?;
            for t in r["tools"].as_array().cloned().unwrap_or_default() {
                let Some(name) = t["name"].as_str() else {
                    continue;
                };
                tools.push(RawTool {
                    name: name.to_string(),
                    description: t["description"].as_str().map(str::to_string),
                    kind: classify(&t),
                    definition: t.clone(),
                });
            }
            cursor = r["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    /// Fetch and classify a connector's tools, updating its status.
    pub(super) async fn refresh_tools(&self, c: &mut ConnectorRow) {
        let result = self.fetch_tools(c).await;
        match result {
            Ok(tools) => {
                c.tools = tools;
                c.status = "ok".into();
                c.status_detail = None;
            }
            Err(e) if e.is::<NeedsSignIn>() => {
                c.status = "needs_sign_in".into();
                c.status_detail = Some("sign in to use this connector".into());
                if c.auth == ConnectorAuth::None {
                    c.auth = ConnectorAuth::Oauth;
                }
            }
            Err(e) => {
                c.status = "error".into();
                c.status_detail = Some(format!("{e:#}"));
            }
        }
        let _ = self.ctx.store.connector_save(c);
        self.ctx
            .bus
            .publish(BusMsg::ConnectorChanged(c.connector_id.clone()));
    }
}
