//! Connector and approval administrative RPCs (`ConnectorAdmin`).

use super::*;

impl Gateway {
    // -----------------------------------------------------------------------
    // Admin
    // -----------------------------------------------------------------------

    /// Fetch and store a connector's icon (its site's favicon), then tell
    /// clients. Failures leave it without one.
    pub(super) async fn fetch_connector_icon(&self, connector_id: &str, url: &str) {
        let Some(base) = self.ctx.cfg.favicon_url.as_deref() else {
            return;
        };
        let Some(address) = crate::integrations::favicon_address(base, url) else {
            return;
        };
        let Some(icon) = crate::integrations::fetch_icon(&self.http, &address).await else {
            tracing::debug!(connector = connector_id, "no icon from {address}");
            return;
        };
        if let Ok(true) = self.ctx.store.connector_set_icon(connector_id, &icon) {
            self.ctx
                .bus
                .publish(BusMsg::ConnectorChanged(connector_id.to_string()));
        }
    }

    fn view(&self, c: &ConnectorRow) -> Result<Value, RpcError> {
        serde_json::to_value(
            self.ctx
                .store
                .connector_view(c)
                .map_err(|e| RpcError::internal(e.to_string()))?,
        )
        .map_err(|e| RpcError::internal(e.to_string()))
    }

    fn get(&self, id: &str) -> Result<ConnectorRow, RpcError> {
        self.ctx
            .store
            .connector_get(id)
            .map_err(|e| RpcError::internal(e.to_string()))?
            .ok_or_else(|| RpcError::not_found(format!("no connector {id}")))
    }
}

#[async_trait::async_trait]
impl ConnectorAdmin for Arc<Gateway> {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let p = if params.is_null() { json!({}) } else { params };
        let bad = |e: serde_json::Error| RpcError::invalid_params(e.to_string());
        match method {
            m::BUILTIN_LIST => Ok(serde_json::to_value(self.builtin_list()).unwrap_or_default()),
            m::APPROVAL_SETTINGS => Ok(serde_json::to_value(self.approval_settings()).unwrap_or_default()),
            m::APPROVAL_SET_STILL_ASK => {
                let sa: StillAsk = serde_json::from_value(p).map_err(bad)?;
                self.ctx.store.setting_set(STILL_ASK_KEY, &sa).map_err(|e| RpcError::internal(e.to_string()))?;
                self.ctx.audit.log("approval.still_ask", serde_json::to_value(sa).unwrap_or_default());
                Ok(serde_json::to_value(self.approval_settings()).unwrap_or_default())
            }
            m::BUILTIN_SET_POLICY => {
                let bp: BuiltinPolicyParams = serde_json::from_value(p).map_err(bad)?;
                let list = self.set_builtin_policy(&bp).map_err(RpcError::invalid_params)?;
                Ok(serde_json::to_value(list).unwrap_or_default())
            }
            m::CONNECTOR_LIST => {
                let list = self
                    .ctx
                    .store
                    .connector_list()
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                let views: Result<Vec<Value>, _> = list.iter().map(|c| self.view(c)).collect();
                Ok(Value::Array(views?))
            }
            m::CONNECTOR_ADD => {
                let a: ConnectorAddParams = serde_json::from_value(p).map_err(bad)?;
                let u = url::Url::parse(&a.url)
                    .map_err(|e| RpcError::invalid_params(format!("bad url: {e}")))?;
                if u.scheme() != "https"
                    && !(u.scheme() == "http"
                        && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
                {
                    return Err(RpcError::invalid_params(
                        "connectors must use https (http only for localhost)",
                    ));
                }
                let auth = a.auth.unwrap_or(if a.token.is_some() {
                    ConnectorAuth::Bearer
                } else {
                    ConnectorAuth::None
                });
                let name = match a.name.as_deref().map(str::trim) {
                    Some(n) if !n.is_empty() => n.to_string(),
                    _ => {
                        let existing = self
                            .ctx
                            .store
                            .connector_list()
                            .map_err(|e| RpcError::internal(e.to_string()))?;
                        let names: Vec<&str> = existing.iter().map(|c| c.name.as_str()).collect();
                        agenthost_proto::default_connector_name(
                            u.host_str().unwrap_or("mcp"),
                            &names,
                        )
                    }
                };
                let mut c = ConnectorRow {
                    connector_id: new_id("con"),
                    name,
                    url: a.url,
                    auth,
                    enabled: true,
                    status: "unknown".into(),
                    status_detail: None,
                    read_policy: ToolPolicy::Auto,
                    write_policy: ToolPolicy::Ask,
                    tools: vec![],
                    oauth_meta: None,
                    created_at: now_ms(),
                    icon: None,
                    delivery_mode: McpDeliveryMode::Auto,
                };
                if let Some(t) = &a.token {
                    self.secrets
                        .set(&secret_name(&c.connector_id, "token"), t.as_bytes())
                        .map_err(|e| RpcError::internal(e.to_string()))?;
                }
                self.ctx
                    .store
                    .connector_insert(&c)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                // On in every workspace; each can switch it off.
                for mut w in self
                    .ctx
                    .store
                    .workspace_list()
                    .map_err(|e| RpcError::internal(e.to_string()))?
                {
                    w.connectors.push(c.connector_id.clone());
                    self.ctx
                        .store
                        .workspace_update(&w)
                        .map_err(|e| RpcError::internal(e.to_string()))?;
                }
                let g = self.clone();
                let (id, url) = (c.connector_id.clone(), c.url.clone());
                tokio::spawn(async move { g.fetch_connector_icon(&id, &url).await });
                self.refresh_tools(&mut c).await;
                self.view(&c)
            }
            m::CONNECTOR_SEARCH => {
                let sp: ConnectorSearchParams = serde_json::from_value(p).map_err(bad)?;
                if sp.query.trim().is_empty() {
                    return Ok(json!([]));
                }
                let Some(base) = self.ctx.cfg.integrations_url.clone() else {
                    return Err(RpcError::new(
                        codes::UNAVAILABLE,
                        "connector search is turned off on this host; add the connector by its address",
                    ));
                };
                let found = crate::integrations::search(&self.http, &base, &sp.query)
                    .await
                    .map_err(|e| RpcError::new(codes::UNAVAILABLE, format!("{e:#}")))?;
                serde_json::to_value(found).map_err(|e| RpcError::internal(e.to_string()))
            }
            m::CONNECTOR_UPDATE => {
                let u: ConnectorUpdateParams = serde_json::from_value(p).map_err(bad)?;
                let mut c = self.get(&u.connector_id)?;
                let mut turned_on = false;
                if let Some(n) = u.name {
                    let n = n.trim();
                    if n.is_empty() {
                        return Err(RpcError::invalid_params("a connector needs a name"));
                    }
                    // Agents see tools as `<slug>__<tool>`: two connectors
                    // with one slug would rename the other's tools.
                    let new_slug = slug(n);
                    if new_slug == BUILTIN_CONNECTOR_ID {
                        return Err(RpcError::invalid_params(format!(
                            "{n} is taken by the host's own tools; pick another name"
                        )));
                    }
                    let others = self
                        .ctx
                        .store
                        .connector_list()
                        .map_err(|e| RpcError::internal(e.to_string()))?;
                    if let Some(o) = others
                        .iter()
                        .find(|o| o.connector_id != c.connector_id && slug(&o.name) == new_slug)
                    {
                        return Err(RpcError::invalid_params(format!(
                            "{} already gives its tools the prefix {new_slug}; pick a name that differs in more than punctuation or case",
                            o.name
                        )));
                    }
                    let old_slug = slug(&c.name);
                    if old_slug != new_slug {
                        let mut r = self.renamed.lock().unwrap();
                        r.insert(old_slug, c.connector_id.clone());
                        r.remove(&new_slug);
                    }
                    c.name = n.to_string();
                }
                if let Some(e) = u.enabled {
                    turned_on = e && !c.enabled;
                    c.enabled = e;
                }
                if let Some(wp) = u.write_policy {
                    c.write_policy = wp;
                }
                if let Some(rp) = u.read_policy {
                    c.read_policy = rp;
                }
                if let Some(dm) = u.delivery_mode {
                    c.delivery_mode = dm;
                }
                if let Some(t) = u.token {
                    self.secrets
                        .set(&secret_name(&c.connector_id, "token"), t.as_bytes())
                        .map_err(|e| RpcError::internal(e.to_string()))?;
                    c.auth = ConnectorAuth::Bearer;
                }
                if let Some(tp) = u.tool_policies {
                    for (tool, pol) in tp {
                        if !c.tools.iter().any(|t| t.name == tool) {
                            return Err(RpcError::invalid_params(format!(
                                "{} has no tool {tool}",
                                c.name
                            )));
                        }
                        self.ctx
                            .store
                            .set_tool_policy(&c.connector_id, &tool, pol)
                            .map_err(|e| RpcError::internal(e.to_string()))?;
                    }
                }
                self.ctx
                    .store
                    .connector_save(&c)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                // Switched off, it was left out of background refreshes.
                if turned_on {
                    let _ = self.refresh_tx.send(c.connector_id.clone());
                }
                self.view(&c)
            }
            m::CONNECTOR_REMOVE => {
                let id: IdParams = serde_json::from_value(p).map_err(bad)?;
                let c = self.get(&id.id)?;
                for w in self
                    .ctx
                    .store
                    .workspace_list()
                    .map_err(|e| RpcError::internal(e.to_string()))?
                {
                    if w.connectors.contains(&c.connector_id) {
                        let mut w = w;
                        w.connectors.retain(|x| *x != c.connector_id);
                        let _ = self.ctx.store.workspace_update(&w);
                    }
                }
                let _ = self.secrets.delete(&secret_name(&c.connector_id, "token"));
                let _ = self.secrets.delete(&secret_name(&c.connector_id, "oauth"));
                self.remotes.lock().unwrap().remove(&c.connector_id);
                self.ctx
                    .store
                    .connector_remove(&c.connector_id)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                Ok(json!({"removed": true}))
            }
            m::CONNECTOR_REFRESH => {
                let id: IdParams = serde_json::from_value(p).map_err(bad)?;
                let mut c = self.get(&id.id)?;
                self.remotes.lock().unwrap().remove(&c.connector_id);
                self.refresh_tools(&mut c).await;
                self.view(&c)
            }
            m::CONNECTOR_SIGN_IN => {
                let id: IdParams = serde_json::from_value(p).map_err(bad)?;
                let mut c = self.get(&id.id)?;
                let url = self.oauth_start(&c).await.map_err(|e| {
                    RpcError::new(
                        codes::UNAVAILABLE,
                        format!("sign-in could not start: {e:#}"),
                    )
                })?;
                // Until the browser comes back: success sets `ok`, failure `error`.
                // Only write `needs_sign_in` if the callback task hasn't already finished.
                if self.oauth.lock().unwrap().contains_key(&c.connector_id) {
                    c.status = "needs_sign_in".into();
                    c.status_detail = Some("waiting for sign-in in the browser".into());
                    let _ = self.ctx.store.connector_save(&c);
                }
                serde_json::to_value(ConnectorSignInResult {
                    authorize_url: Some(url),
                    status: "waiting_for_browser".into(),
                })
                .map_err(|e| RpcError::internal(e.to_string()))
            }
            _ => Err(RpcError::new(codes::METHOD_NOT_FOUND, method.to_string())),
        }
    }

    fn pending(&self) -> Vec<PendingApproval> {
        let mut v: Vec<PendingApproval> = self
            .approvals
            .lock()
            .unwrap()
            .values()
            .map(|p| p.info.clone())
            .collect();
        v.sort_by_key(|a| a.requested_at);
        v
    }

    fn respond(&self, p: &ApprovalRespondParams, who: &Principal) -> Result<(), RpcError> {
        let mut approvals = self.approvals.lock().unwrap();
        if let Some(x) = approvals.get(&p.approval_id) {
            if x.desktop_only && p.decision == ApprovalDecision::Approve && !who.capabilities.contains(&m::Capability::Admin) {
                return Err(RpcError::new(codes::CAPABILITY_DENIED, "this can only be approved on the desktop")
                    .with_data(json!({"required": "admin"})));
            }
        }
        let pending = approvals.remove(&p.approval_id);
        drop(approvals);
        match pending {
            Some(x) => {
                let _ = x.tx.send((p.decision, who.label.clone()));
                Ok(())
            }
            None => Err(RpcError::not_found(
                "no such pending approval (already answered or expired)",
            )),
        }
    }

    fn pending_decisions(&self, session_id: Option<&str>) -> Vec<AgentDecision> {
        Gateway::pending_decisions(self, session_id)
    }

    fn answer_decision(&self, p: &DecisionAnswerParams, who: &Principal) -> Result<(), RpcError> {
        Gateway::answer_decision(self, p, who)
    }

    fn builtin_tool_defs(&self) -> Vec<Value> {
        self.builtin_tool_defs_for_usage()
    }
}
