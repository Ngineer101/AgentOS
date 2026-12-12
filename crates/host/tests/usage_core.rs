//! In-process end-to-end tests for protocol 31 deep usage analytics (`usage.get`,
//! `usage.session`, `usage.set_deferral`), inline connector schema sizing,
//! harness-aware delivery modes, and admin capability boundaries.

mod common;

use agenthost_host::store::{ConnectorRow, GatewayRequestRow, RawTool};
use agenthost_host::{mcp, usage, Host};
use agenthost_proto::jsonrpc::codes;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::json;

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP")
        .unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

#[test]
fn usage_report_session_detail_and_deferral_policy_end_to_end() {
    let dir = tempdir();
    let cfg = common::test_config(dir.path());
    let host = Host::open(cfg).unwrap();

    // Create a workspace with CLAUDE.md so repo instructions show up in context budget.
    let ws_dir = dir.path().join("ws_alpha");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::write(
        ws_dir.join("CLAUDE.md"),
        "# Project Rules\nAlways run tests before merging.\n",
    )
    .unwrap();
    host.ctx
        .store
        .workspace_insert(&Workspace {
            workspace_id: "ws_alpha".into(),
            name: "Alpha".into(),
            path: ws_dir.display().to_string(),
            kind: WorkspaceKind::Folder,
            network: NetworkProfile::default(),
            connectors: vec!["con_posthog".into()],
            skills: Default::default(),
            memory: Default::default(),
            created_at: 1_000,
            default_agent: None,
            default_profile_id: None,
        })
        .unwrap();

    // Insert a heavy connector directly in the store and enable it on the workspace.
    let huge_desc = "PostHog analytics query documentation and examples. ".repeat(500);
    let conn_row = ConnectorRow {
        connector_id: "con_posthog".into(),
        name: "PostHog".into(),
        url: "https://mcp.posthog.com/mcp".into(),
        auth: ConnectorAuth::None,
        enabled: true,
        status: "ok".into(),
        status_detail: None,
        read_policy: ToolPolicy::Auto,
        write_policy: ToolPolicy::Ask,
        tools: vec![RawTool {
            name: "exec".into(),
            description: Some("Execute PostHog analytics command".into()),
            kind: ToolKind::Read,
            definition: json!({
                "name": "exec",
                "description": "Execute PostHog analytics command",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "command": {"type": "string", "description": huge_desc}
                    }
                }
            }),
        }],
        oauth_meta: None,
        created_at: 1000,
        icon: None,
        delivery_mode: McpDeliveryMode::Auto,
    };
    host.ctx.store.connector_insert(&conn_row).unwrap();

    // connector_view reports exact tiktoken schema_bytes, schema_tokens, and delivery_mode.
    let ph = host.ctx.store.connector_view(&conn_row).unwrap();
    assert!(
        ph.schema_tokens >= 2_500,
        "expected heavy schema tokens, got {}",
        ph.schema_tokens
    );
    assert!(ph.schema_bytes > 10_000);
    assert_eq!(ph.delivery_mode, McpDeliveryMode::Auto);

    // Seed two sessions: one OpenCode session (with exact gateway cost & eager MCP turns)
    // and one Claude session (with subscription API-equiv & rewound waste).
    let now = agenthost_host::util::now_ms();
    let mk_session = |sid: &str, agent: AgentKind, title: &str| Session {
        session_id: sid.into(),
        workspace_id: "ws_alpha".into(),
        agent,
        profile_id: None,
        state: SessionState::Idle,
        state_reason: None,
        acp_session_id: None,
        title: Some(title.into()),
        created_at: now - 60_000,
        updated_at: now - 10_000,
        last_seq: 0,
        archived_at: None,
        worktree: None,
        config_options: vec![],
        side_questions: false,
        commands: vec![],
        pull_request: None,
        automation_id: None,
        pinned_at: None,
        queue_paused: false,
        approval_mode: ApprovalMode::Ask,
        allowed_hosts: vec![],
        forked_from: None,
    };

    host.ctx
        .store
        .session_insert(&mk_session("ses_oc", AgentKind::Opencode, "Gateway API Session"))
        .unwrap();
    host.ctx
        .store
        .session_insert(&mk_session("ses_cl", AgentKind::Claude, "Claude Sub Session"))
        .unwrap();

    // OpenCode turns + exact Vercel AI Gateway row
    let ev_p1 = host
        .ctx
        .store
        .append_event("ses_oc", EventType::Prompt, json!({"text": "Check metrics"}))
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_oc",
            EventType::SessionState,
            json!({"state": "running", "prompt_seq": ev_p1.seq}),
        )
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_oc",
            EventType::ToolCall,
            json!({"tool_call_id": "tc1", "tool_name": "posthog__exec", "source": "mcp", "arguments": {"command": "stats"}}),
        )
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_oc",
            EventType::ToolResult,
            json!({"tool_call_id": "tc1", "status": "ok", "output": "ok", "sent_bytes": 4000, "raw_bytes": 4000}),
        )
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_oc",
            EventType::TurnEnd,
            json!({
                "prompt_seq": ev_p1.seq,
                "stop_reason": "end_turn",
                "model": "moonshotai/kimi-k2.5",
                "usage": {"inputTokens": 2000, "cachedReadTokens": 8000, "outputTokens": 600, "thoughtTokens": 100}
            }),
        )
        .unwrap();
    host.ctx
        .store
        .gateway_request_insert(&GatewayRequestRow {
            session_id: "ses_oc".into(),
            gateway: "vercel".into(),
            model: Some("moonshotai/kimi-k2.5".into()),
            ts: now - 30_000,
            ttft_ms: Some(420),
            duration_ms: 2_420,
            input_tokens: 2_000,
            cached_tokens: 8_000,
            output_tokens: 600,
            reasoning_tokens: 100,
            cost_usd: Some(0.025),
            cost_exact: true,
        })
        .unwrap();

    // Claude session with Turn 1, Turn 2 (cache bust), Rewind, and /btw side turn
    let cp1 = host
        .ctx
        .store
        .append_event("ses_cl", EventType::Prompt, json!({"text": "Refactor parser"}))
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_cl",
            EventType::TurnEnd,
            json!({
                "prompt_seq": cp1.seq,
                "stop_reason": "end_turn",
                "model": "claude-opus-4-6",
                "context_used": 12000,
                "usage": {"input_tokens": 1000, "cache_read_input_tokens": 9000, "cache_creation_input_tokens": 2000, "output_tokens": 500}
            }),
        )
        .unwrap();
    let cp2 = host
        .ctx
        .store
        .append_event("ses_cl", EventType::Prompt, json!({"text": "Try again"}))
        .unwrap();
    let ct2 = host
        .ctx
        .store
        .append_event(
            "ses_cl",
            EventType::TurnEnd,
            json!({
                "prompt_seq": cp2.seq,
                "stop_reason": "end_turn",
                "model": "claude-opus-4-6",
                "context_used": 14000,
                "usage": {"input_tokens": 14000, "cache_read_input_tokens": 0, "output_tokens": 300}
            }),
        )
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_cl",
            EventType::SessionRewound,
            json!({"cutoff_seq": cp1.seq + 1, "replaced_prompt_seq": cp2.seq, "restored_files": false}),
        )
        .unwrap();
    assert!(ct2.seq > cp1.seq + 1);
    host.ctx
        .store
        .append_event(
            "ses_cl",
            EventType::SideEnd,
            json!({"side_id": "s1", "stop_reason": "end_turn", "usage": {"input_tokens": 400, "output_tokens": 100}}),
        )
        .unwrap();

    let builtins = mcp::default_builtin_tool_defs(true, true);

    // Query usage.get
    let report = usage::get(
        &host.ctx,
        &builtins,
        &UsageParams {
            since: None,
            day_start: Some(now - 1_000),
            days: 7,
            tz_offset_ms: None,
            workspace_id: None,
            agent: None,
        },
    )
    .unwrap();

    assert_eq!(report.sessions, 2);
    assert_eq!(report.turns, 3);
    assert!(
        (report.billed_usd - 0.025).abs() < 1e-6,
        "exact gateway cost should be billed_usd (got {})",
        report.billed_usd
    );
    assert!(
        report.sub_equiv_usd > 0.0,
        "Claude subscription should appear under sub_equiv_usd"
    );
    assert_eq!(report.cache_busts, 1);
    assert_eq!(report.rewound_count, 1);
    assert_eq!(report.rewound_tokens, 14_300);
    assert_eq!(report.background_tokens, 500);
    assert_eq!(report.models.len(), 2);

    // PostHog connector should trigger HeavyEager alert from OpenCode's eager turn,
    // while Claude's native Tool Search turn is NOT double-counted as eager!
    let ph_srv = report
        .mcp_servers
        .iter()
        .find(|s| s.connector_id == "con_posthog")
        .unwrap();
    assert_eq!(
        ph_srv.eager_turns, 1,
        "only OpenCode turn should count as eager, not Claude"
    );
    assert_eq!(ph_srv.calls, 1);
    assert!(report
        .mcp_alerts
        .iter()
        .any(|a| a.connector_id == "con_posthog" && a.kind == McpAlertKind::HeavyEager));

    // Workspace context budget detects CLAUDE.md
    let wb = report
        .workspaces
        .iter()
        .find(|w| w.workspace_id == "ws_alpha")
        .unwrap();
    assert_eq!(wb.repo_instruction_file.as_deref(), Some("CLAUDE.md"));
    assert!(wb.repo_instruction_tokens > 0);

    // Query usage.session for ses_cl
    let detail = usage::session_detail(
        &host.ctx,
        &builtins,
        &UsageSessionParams {
            session_id: "ses_cl".into(),
        },
    )
    .unwrap();
    assert_eq!(detail.turns.len(), 2);
    assert!(detail.turns[1].cache_bust);
    assert_eq!(detail.side_and_title_tokens, 500);

    // Admin updates deferral policy and persists cleanly
    let saved = usage::set_deferral(
        &host.ctx,
        McpDeferralPolicy {
            claude_tool_search_pct: 10,
            defer_eager_harnesses: true,
            eager_tool_threshold_tokens: 2_000,
            eager_total_budget_tokens: 6_000,
        },
    )
    .unwrap();
    assert!(saved.defer_eager_harnesses);
    assert_eq!(saved.claude_tool_search_pct, 10);
    assert_eq!(mcp::deferral_policy(&host.ctx.store), saved);

    // Verify invalid claude_tool_search_pct > 100 is rejected cleanly.
    let err = usage::set_deferral(
        &host.ctx,
        McpDeferralPolicy {
            claude_tool_search_pct: 150,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code, codes::INVALID_PARAMS);

    // Verify non-admin capability enforcement:
    assert_eq!(
        m::required_capability(m::USAGE_GET),
        Some(m::Capability::Read)
    );
    assert_eq!(
        m::required_capability(m::USAGE_SESSION),
        Some(m::Capability::Read)
    );
    assert_eq!(
        m::required_capability(m::USAGE_SET_DEFERRAL),
        Some(m::Capability::Admin)
    );
    assert_eq!(
        m::required_capability(m::USAGE_QUOTAS),
        Some(m::Capability::Read)
    );
}

#[tokio::test]
async fn usage_quotas_end_to_end_with_cache_and_local_activity() {
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::service::service_fn;
    use hyper::{Request, Response};
    use hyper_util::rt::TokioIo;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir();
    let cfg = common::test_config(dir.path());

    // Fake installed agent binaries inside test tools_dir + fake `agy` script.
    let bin_dir = cfg.tools_dir.join("node_modules/.bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    for name in ["claude-agent-acp", "codex-acp"] {
        let p = bin_dir.join(name);
        std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let agy_bin = dir.path().join("agy");
    std::fs::write(
        &agy_bin,
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "agy 1.2.3"
  exit 0
fi
cat <<'EOF'
{"command":{"status":"SUCCESS","data":{"plan":"google_ai_pro","groups":[{"id":"gemini-models","description":"Gemini Models","buckets":[{"id":"5-hour","window":"5h","remaining_fraction":0.8,"reset_time":"2026-12-10T01:00:00Z"},{"id":"weekly","window":"7d","remaining_fraction":0.55,"reset_time":"2026-12-15T00:00:00Z"}]}]}}}
EOF
"#,
    )
    .unwrap();
    std::fs::set_permissions(&agy_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Fake credentials in isolated test home_dir.
    std::fs::create_dir_all(cfg.home_dir.join(".claude")).unwrap();
    std::fs::write(
        cfg.home_dir.join(".claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"tok_claude_test","subscriptionType":"max_5x"}}"#,
    )
    .unwrap();
    std::fs::write(cfg.home_dir.join(".claude.json"), "{}").unwrap();

    std::fs::create_dir_all(cfg.home_dir.join(".codex/sessions/2026/12/09")).unwrap();
    std::fs::write(
        cfg.home_dir.join(".codex/auth.json"),
        r#"{"tokens":{"access_token":"tok_codex_test","account_id":"acct_123"}}"#,
    )
    .unwrap();
    std::fs::write(
        cfg.home_dir
            .join(".codex/sessions/2026/12/09/rollout-2026-12-09-s1.jsonl"),
        r#"{"timestamp":"2026-12-09T20:00:00Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"plus","primary":{"used_percent":45.0,"window_minutes":300,"resets_at":1796900000},"secondary":{"used_percent":19.0,"window_minutes":10080,"resets_at":1797300000}}}}"#,
    )
    .unwrap();

    std::fs::create_dir_all(cfg.home_dir.join(".gemini/antigravity-cli")).unwrap();

    // Start a tiny local HTTP server for Claude (200) and Codex (503 to verify rollout fallback!).
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let svc = service_fn(|req: Request<hyper::body::Incoming>| async move {
                    let resp = match req.uri().path() {
                        "/claude" => Response::builder()
                            .status(200)
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from(
                                r#"{"five_hour":{"utilization":34.0,"resets_at":"2026-12-10T02:00:00Z"},"seven_day":{"utilization":58.5,"resets_at":"2026-12-16T00:00:00Z"},"extra_usage":{"is_enabled":true,"monthly_limit":5000,"used_credits":750,"utilization":15.0}}"#,
                            )))
                            .unwrap(),
                        "/codex" => Response::builder()
                            .status(503)
                            .body(Full::new(Bytes::from("unavailable")))
                            .unwrap(),
                        _ => Response::builder()
                            .status(404)
                            .body(Full::new(Bytes::new()))
                            .unwrap(),
                    };
                    Ok::<_, std::convert::Infallible>(resp)
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    std::env::set_var("AGENTHOST_CLAUDE_USAGE_URL", format!("http://{addr}/claude"));
    std::env::set_var("AGENTHOST_CODEX_USAGE_URL", format!("http://{addr}/codex"));
    std::env::set_var("AGENTHOST_ANTIGRAVITY_BIN", agy_bin.display().to_string());

    let host = Host::open(cfg).unwrap();
    let now = agenthost_host::util::now_ms();

    // Seed a Claude session with one turn today and one turn 3 days ago.
    let ws_dir = dir.path().join("ws_q");
    std::fs::create_dir_all(&ws_dir).unwrap();
    host.ctx
        .store
        .workspace_insert(&Workspace {
            workspace_id: "ws_q".into(),
            name: "Quotas".into(),
            path: ws_dir.display().to_string(),
            kind: WorkspaceKind::Folder,
            network: NetworkProfile::default(),
            connectors: vec![],
            skills: Default::default(),
            memory: Default::default(),
            created_at: now - 4 * 86_400_000,
            default_agent: None,
            default_profile_id: None,
        })
        .unwrap();
    host.ctx
        .store
        .session_insert(&Session {
            session_id: "ses_q_cl".into(),
            workspace_id: "ws_q".into(),
            agent: AgentKind::Claude,
            profile_id: None,
            state: SessionState::Idle,
            state_reason: None,
            acp_session_id: None,
            title: Some("Quota test".into()),
            created_at: now - 3 * 86_400_000,
            updated_at: now - 3_600_000,
            last_seq: 0,
            archived_at: None,
            worktree: None,
            config_options: vec![],
            side_questions: false,
            commands: vec![],
            pull_request: None,
            automation_id: None,
            pinned_at: None,
            queue_paused: false,
            approval_mode: ApprovalMode::Ask,
            allowed_hosts: vec![],
            forked_from: None,
        })
        .unwrap();
    host.ctx
        .store
        .append_event(
            "ses_q_cl",
            EventType::TurnEnd,
            json!({"model": "claude-sonnet-4-6", "usage": {"inputTokens": 1000, "outputTokens": 500}}),
        )
        .unwrap();

    // Also seed a gateway session with one request today and one 3 days ago to verify 24h vs 7d split.
    host.ctx
        .store
        .session_insert(&Session {
            session_id: "ses_q_cx".into(),
            workspace_id: "ws_q".into(),
            agent: AgentKind::Codex,
            profile_id: None,
            state: SessionState::Idle,
            state_reason: None,
            acp_session_id: None,
            title: Some("Codex local split".into()),
            created_at: now - 3 * 86_400_000,
            updated_at: now - 3_600_000,
            last_seq: 0,
            archived_at: None,
            worktree: None,
            config_options: vec![],
            side_questions: false,
            commands: vec![],
            pull_request: None,
            automation_id: None,
            pinned_at: None,
            queue_paused: false,
            approval_mode: ApprovalMode::Ask,
            allowed_hosts: vec![],
            forked_from: None,
        })
        .unwrap();
    host.ctx
        .store
        .gateway_request_insert(&GatewayRequestRow {
            session_id: "ses_q_cx".into(),
            gateway: "vercel".into(),
            model: Some("gpt-5.3-codex".into()),
            ts: now - 2 * 3_600_000,
            ttft_ms: Some(200),
            duration_ms: 1_000,
            input_tokens: 1_000,
            cached_tokens: 0,
            output_tokens: 200,
            reasoning_tokens: 0,
            cost_usd: Some(0.05),
            cost_exact: true,
        })
        .unwrap();
    host.ctx
        .store
        .gateway_request_insert(&GatewayRequestRow {
            session_id: "ses_q_cx".into(),
            gateway: "vercel".into(),
            model: Some("gpt-5.3-codex".into()),
            ts: now - 3 * 86_400_000,
            ttft_ms: Some(200),
            duration_ms: 1_000,
            input_tokens: 4_000,
            cached_tokens: 0,
            output_tokens: 800,
            reasoning_tokens: 0,
            cost_usd: Some(0.20),
            cost_exact: true,
        })
        .unwrap();

    let report = usage::quotas::get(&host.ctx, &UsageQuotasParams::default())
        .await
        .unwrap();
    assert!(!report.cached);
    assert!(report.providers.len() >= 3);

    // Claude: live API + local 24h/7d activity.
    let claude = report
        .providers
        .iter()
        .find(|p| p.agent == AgentKind::Claude)
        .unwrap();
    assert_eq!(claude.source, QuotaSource::Live);
    assert_eq!(claude.plan.as_deref(), Some("Max 5x"));
    assert_eq!(claude.windows.len(), 2);
    assert_eq!(claude.windows[0].used_pct, 34.0);
    assert_eq!(claude.windows[1].used_pct, 58.5);
    assert_eq!(claude.credits.as_ref().unwrap().used_usd, Some(7.5));
    assert_eq!(claude.local.daily_tokens, 1_500);
    assert_eq!(claude.local.weekly_tokens, 1_500);

    // Codex: HTTP 503 fell back cleanly to local rollout JSONL rate_limits,
    // and local activity splits 24h (1,200) vs 7d (6,000)!
    let codex = report
        .providers
        .iter()
        .find(|p| p.agent == AgentKind::Codex)
        .unwrap();
    assert_eq!(codex.source, QuotaSource::LocalLog);
    assert_eq!(codex.plan.as_deref(), Some("Plus"));
    assert_eq!(codex.windows.len(), 2);
    assert_eq!(codex.windows[0].used_pct, 45.0);
    assert_eq!(codex.windows[1].used_pct, 19.0);
    assert_eq!(codex.local.daily_tokens, 1_200);
    assert_eq!(codex.local.weekly_tokens, 6_000);
    assert!(codex.error.is_some());

    // Antigravity: `agy usage --json` parsed cleanly!
    let agy = report
        .providers
        .iter()
        .find(|p| p.agent == AgentKind::Antigravity)
        .unwrap();
    assert_eq!(agy.source, QuotaSource::Live);
    assert_eq!(agy.plan.as_deref(), Some("Google AI Pro"));
    assert_eq!(agy.windows.len(), 2);
    assert_eq!(agy.windows[0].group.as_deref(), Some("Gemini"));
    assert!((agy.windows[0].used_pct - 20.0).abs() < 0.01);
    assert!((agy.windows[1].used_pct - 45.0).abs() < 0.01);

    // Second call (even with force: true within 30s cooldown) serves cache.
    let cached = usage::quotas::get(
        &host.ctx,
        &UsageQuotasParams {
            force: true,
            progressive: false,
        },
    )
    .await
    .unwrap();
    assert!(cached.cached);
    assert_eq!(cached.providers.len(), report.providers.len());

    // Progressive (protocol 34): with nothing known, the call answers at once
    // with every provider marked as refreshing, and each one's numbers follow
    // on the bus.
    host.ctx.quota_cache.clear();
    let mut bus = host.ctx.bus.subscribe();
    let progressive = UsageQuotasParams {
        force: false,
        progressive: true,
    };
    let first = usage::quotas::get(&host.ctx, &progressive).await.unwrap();
    assert!(!first.cached);
    assert_eq!(first.providers.len(), report.providers.len());
    for p in &first.providers {
        let asks = matches!(
            p.agent,
            AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity
        );
        assert_eq!(p.refreshing, asks, "{}", p.id);
        if asks {
            assert!(p.windows.is_empty(), "{}", p.id);
        }
    }
    // Asking again meanwhile starts nothing new: still three answers in all.
    let again = usage::quotas::get(&host.ctx, &progressive).await.unwrap();
    assert!(again.providers.iter().any(|p| p.refreshing));
    let mut arrived: Vec<ProviderQuota> = vec![];
    while arrived.len() < 3 {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(20), bus.recv())
            .await
            .expect("a usage.quota_changed for every provider")
            .unwrap();
        if let agenthost_host::bus::BusMsg::QuotaChanged(q) = msg {
            assert!(!q.refreshing);
            arrived.push(q);
        }
    }
    let agy = arrived
        .iter()
        .find(|p| p.agent == AgentKind::Antigravity)
        .unwrap();
    assert_eq!(agy.windows.len(), 2);
    let claude = arrived
        .iter()
        .find(|p| p.agent == AgentKind::Claude)
        .unwrap();
    assert_eq!(claude.windows[0].used_pct, 34.0);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), async {
            loop {
                if let Ok(agenthost_host::bus::BusMsg::QuotaChanged(_)) = bus.recv().await {
                    break;
                }
            }
        })
        .await
        .is_err(),
        "the second call must not read the providers again"
    );
    // Now everything is known: served from the cache, nothing refreshing.
    let done = usage::quotas::get(&host.ctx, &progressive).await.unwrap();
    assert!(done.cached);
    assert!(done.providers.iter().all(|p| !p.refreshing));
    assert_eq!(
        done.providers
            .iter()
            .find(|p| p.agent == AgentKind::Codex)
            .unwrap()
            .windows
            .len(),
        2
    );

    std::env::remove_var("AGENTHOST_CLAUDE_USAGE_URL");
    std::env::remove_var("AGENTHOST_CODEX_USAGE_URL");
    std::env::remove_var("AGENTHOST_ANTIGRAVITY_BIN");
    server.abort();
}
