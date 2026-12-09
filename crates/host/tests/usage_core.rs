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
}
