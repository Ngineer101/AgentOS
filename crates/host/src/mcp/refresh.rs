//! Keeps connectors' tool lists current without the user asking.
//!
//! A connector's tools are stored when it is added or signed in to. Servers
//! add, change and remove tools afterwards, so the host fetches the list
//! again: shortly after it starts, every `connector_refresh_every`, when a
//! connector is switched back on, and when a server forgets the host's
//! session (what a new deployment does).

use super::*;

/// How often the task wakes to see whether a refresh is due. It compares the
/// wall clock, so a computer that slept still refreshes soon after waking.
const WAKE_EVERY: Duration = Duration::from_secs(5 * 60);
/// The first refresh after the host starts waits this long, out of the way
/// of sessions resuming.
const START_DELAY: Duration = Duration::from_secs(60);
/// A server that keeps dropping sessions gets its tools fetched again at
/// most this often.
const SETTLE_MS: i64 = 10 * 60 * 1000;

/// Names of the tools added, removed and changed between two lists.
fn tool_changes(old: &[RawTool], new: &[RawTool]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut added, mut changed) = (vec![], vec![]);
    for t in new {
        match old.iter().find(|o| o.name == t.name) {
            None => added.push(t.name.clone()),
            Some(o) if o != t => changed.push(t.name.clone()),
            Some(_) => {}
        }
    }
    let removed = old
        .iter()
        .filter(|o| !new.iter().any(|t| t.name == o.name))
        .map(|o| o.name.clone())
        .collect();
    (added, removed, changed)
}

impl Gateway {
    pub(super) fn spawn_tool_refresh(
        self: &Arc<Self>,
        mut asked: tokio::sync::mpsc::UnboundedReceiver<String>,
    ) {
        let Some(every) = self.ctx.cfg.connector_refresh_every else {
            return;
        };
        let g = self.clone();
        tokio::spawn(async move {
            let every_ms = every.as_millis() as i64;
            let mut due = now_ms() + every.min(START_DELAY).as_millis() as i64;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(every.min(WAKE_EVERY)) => {
                        if now_ms() >= due {
                            g.refresh_all_quietly().await;
                            due = now_ms() + every_ms;
                        }
                    }
                    Some(id) = asked.recv() => g.refresh_quietly(&id).await,
                }
            }
        });
    }

    /// A connector's server may have new tools: fetch them soon, unless
    /// that was asked a moment ago.
    pub(super) fn tools_may_have_changed(&self, connector_id: &str) {
        let now = now_ms();
        {
            let mut asked = self.refresh_asked.lock().unwrap();
            if asked.get(connector_id).is_some_and(|t| now - t < SETTLE_MS) {
                return;
            }
            asked.insert(connector_id.to_string(), now);
        }
        let _ = self.refresh_tx.send(connector_id.to_string());
    }

    async fn refresh_all_quietly(&self) {
        let ids = self
            .ctx
            .store
            .connector_list()
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.connector_id);
        futures::future::join_all(ids.map(|id| async move { self.refresh_quietly(&id).await })).await;
    }

    /// Fetch a connector's tools again in the background. Unlike a refresh
    /// the user asked for, a server that can't be reached changes nothing:
    /// the stored tools stay, and the next round tries again.
    async fn refresh_quietly(&self, connector_id: &str) {
        let Ok(Some(c)) = self.ctx.store.connector_get(connector_id) else {
            return;
        };
        // Off, waiting for the user to sign in, or mid sign-in: nothing to fetch.
        if !c.enabled
            || c.status == "needs_sign_in"
            || self.oauth.lock().unwrap().contains_key(connector_id)
        {
            return;
        }
        // A new session: some servers fix a session's tools when it starts.
        self.remotes.lock().unwrap().remove(connector_id);
        let fetched = self.fetch_tools(&c).await;
        // The row as it is now: the user may have renamed the connector or
        // changed its policy while the server answered.
        let Ok(Some(mut c)) = self.ctx.store.connector_get(connector_id) else {
            return;
        };
        match fetched {
            Ok(tools) => {
                if c.tools == tools && c.status == "ok" {
                    return;
                }
                if c.tools != tools {
                    let (added, removed, changed) = tool_changes(&c.tools, &tools);
                    self.ctx.audit.log(
                        "connector.tools_changed",
                        json!({"connector_id": c.connector_id, "name": c.name,
                               "added": added, "removed": removed, "changed": changed}),
                    );
                }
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
                tracing::debug!(connector = %c.name, "background tool refresh failed: {e:#}");
                return;
            }
        }
        let _ = self.ctx.store.connector_save(&c);
        self.ctx
            .bus
            .publish(BusMsg::ConnectorChanged(c.connector_id.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::test_mcp_server as mcp_server;
    use std::sync::atomic::Ordering::SeqCst;

    fn tool(name: &str, desc: &str) -> RawTool {
        RawTool {
            name: name.into(),
            description: Some(desc.into()),
            kind: ToolKind::Write,
            definition: json!({"name": name, "description": desc}),
        }
    }

    #[test]
    fn names_what_changed() {
        let old = [tool("keep", "a"), tool("edit", "a"), tool("gone", "a")];
        let new = [tool("keep", "a"), tool("edit", "b"), tool("new", "a")];
        assert_eq!(
            tool_changes(&old, &new),
            (vec!["new".to_string()], vec!["gone".to_string()], vec!["edit".to_string()])
        );
    }

    /// A gateway that isn't listening for agents but refreshes connectors
    /// every `every`, with one connector added from a test server.
    async fn refreshing(
        every: Duration,
    ) -> (tempfile::TempDir, Arc<Gateway>, mcp_server::TestMcp, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = crate::HostConfig::in_dir(dir.path());
        cfg.connector_refresh_every = Some(every);
        let host = crate::Host::open(cfg).unwrap();
        let (refresh_tx, refresh_rx) = tokio::sync::mpsc::unbounded_channel();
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
            refresh_tx,
            token_locks: Mutex::new(HashMap::new()),
            automations: Default::default(),
        });
        gw.spawn_tool_refresh(refresh_rx);
        let server = mcp_server::start(None).await;
        let added = gw
            .call(m::CONNECTOR_ADD, json!({"url": server.url, "name": "Test"}))
            .await
            .unwrap();
        assert_eq!(added["status"], "ok", "{added}");
        let id = added["connector_id"].as_str().unwrap().to_string();
        assert_eq!(names(&gw, &id), ["echo", "create_note"]);
        (dir, gw, server, id)
    }

    fn search_tool() -> Value {
        json!({"name":"search","description":"Search notes","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}})
    }

    fn names(gw: &Gateway, id: &str) -> Vec<String> {
        let c = gw.ctx.store.connector_get(id).unwrap().unwrap();
        c.tools.into_iter().map(|t| t.name).collect()
    }

    /// Wait until the connector's stored tools are exactly `want`.
    async fn wait_tools(gw: &Gateway, id: &str, want: &[&str]) {
        let start = Instant::now();
        while names(gw, id) != want {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "tools stayed {:?}, wanted {want:?}",
                names(gw, id)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn set_enabled(gw: &Arc<Gateway>, id: &str, on: bool) {
        gw.call(m::CONNECTOR_UPDATE, json!({"connector_id": id, "enabled": on}))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn tools_are_refreshed_on_a_timer() {
        let (_dir, gw, server, id) = refreshing(Duration::from_millis(100)).await;
        let mut bus = gw.ctx.bus.subscribe();

        // The server ships a new tool: it appears without anyone asking,
        // classified like any other, and clients are told.
        server.state.extra_tools.lock().unwrap().push(search_tool());
        wait_tools(&gw, &id, &["echo", "create_note", "search"]).await;
        let c = gw.ctx.store.connector_get(&id).unwrap().unwrap();
        assert_eq!(c.tools[2].kind, ToolKind::Read);
        assert!(matches!(bus.try_recv(), Ok(BusMsg::ConnectorChanged(x)) if x == id));
        // Rounds that find nothing new say nothing.
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(bus.try_recv().is_err());

        // A server that is down for a while changes nothing: the tools stay
        // and the connector isn't marked broken.
        server.state.down.store(true, SeqCst);
        tokio::time::sleep(Duration::from_millis(400)).await;
        let c = gw.ctx.store.connector_get(&id).unwrap().unwrap();
        assert_eq!((c.status.as_str(), c.tools.len()), ("ok", 3), "{:?}", c.status_detail);

        // Back up, with the tool withdrawn: it goes.
        server.state.extra_tools.lock().unwrap().clear();
        server.state.down.store(false, SeqCst);
        wait_tools(&gw, &id, &["echo", "create_note"]).await;

        // The user renamed the connector meanwhile: a refresh keeps that.
        gw.call(m::CONNECTOR_UPDATE, json!({"connector_id": id, "name": "Notes"}))
            .await
            .unwrap();
        server.state.extra_tools.lock().unwrap().push(search_tool());
        wait_tools(&gw, &id, &["echo", "create_note", "search"]).await;
        assert_eq!(gw.ctx.store.connector_get(&id).unwrap().unwrap().name, "Notes");

        // A connector that is switched off is left alone.
        set_enabled(&gw, &id, false).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let inits = server.state.inits.load(SeqCst);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(server.state.inits.load(SeqCst), inits);
    }

    #[tokio::test]
    async fn a_redeployed_server_gets_its_tools_fetched_again() {
        // The timer is far off: only the dropped session can cause the refresh.
        let (_dir, gw, server, id) = refreshing(Duration::from_secs(3600)).await;
        let c = gw.ctx.store.connector_get(&id).unwrap().unwrap();

        // A new deployment: old sessions are gone, and there is a new tool.
        server.state.extra_tools.lock().unwrap().push(search_tool());
        server.state.deploys.fetch_add(1, SeqCst);

        // A call still works (the host starts a new session)…
        let call = json!({"name": "echo", "arguments": {"text": "hi"}});
        let r = gw.remote_call(&c, "tools/call", call.clone()).await.unwrap();
        assert_eq!(r["content"][0]["text"], "echo: hi");
        // …and the host has noticed the new tool.
        wait_tools(&gw, &id, &["echo", "create_note", "search"]).await;

        // A server that drops sessions again right away isn't fetched from
        // on every call.
        server.state.extra_tools.lock().unwrap().clear();
        server.state.deploys.fetch_add(1, SeqCst);
        gw.remote_call(&c, "tools/call", call).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(names(&gw, &id), ["echo", "create_note", "search"]);
    }

    #[tokio::test]
    async fn switching_a_connector_back_on_fetches_its_tools() {
        let (_dir, gw, server, id) = refreshing(Duration::from_secs(3600)).await;
        set_enabled(&gw, &id, false).await;
        server.state.extra_tools.lock().unwrap().push(search_tool());
        set_enabled(&gw, &id, true).await;
        wait_tools(&gw, &id, &["echo", "create_note", "search"]).await;
    }
}
