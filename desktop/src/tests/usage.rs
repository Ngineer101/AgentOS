//! UI & admin-boundary tests for `Settings -> Usage`, inline Connectors
//! footprint, and the Home Tokens card shortcut.

use super::{ui_scene, ui_state};
use crate::look::Look;
use crate::model::{Tab, UsageSubTab};
use agenthost_proto::*;

fn sample_usage_report() -> UsageReport {
    UsageReport {
        since: Some(1_700_000_000_000),
        until: 1_700_600_000_000,
        sessions: 2,
        interactive_sessions: 1,
        automation_sessions: 1,
        turns: 10,
        prior_total_tokens: Some(80_000),
        prior_cache_hit_pct: Some(72),
        tokens: TokenBreakdown {
            fresh_input: 12_000,
            cache_read: 95_000,
            cache_write: 8_000,
            cache_write_5m: 6_000,
            cache_write_1h: 2_000,
            output: 4_500,
            thought: 1_500,
        },
        warm_cache_hit_pct: Some(88),
        cold_cache_hit_pct: Some(45),
        cache_busts: 1,
        billed_usd: 0.42,
        billed_cache_saved_usd: 0.18,
        billed_sources: vec!["Vercel Gateway".into()],
        sub_equiv_usd: 4.85,
        sub_cache_saved_usd: 2.10,
        interactive_equiv_usd: 4.85,
        automation_equiv_usd: 0.42,
        wasted_tokens: 6_200,
        rewound_tokens: 4_800,
        rewound_count: 1,
        cancelled_error_tokens: 900,
        background_tokens: 500,
        daily: vec![
            DailyTokenBucket {
                day_start_ms: 1_700_500_000_000,
                tokens: TokenBreakdown {
                    fresh_input: 5_000,
                    cache_read: 40_000,
                    cache_write: 3_000,
                    cache_write_5m: 3_000,
                    cache_write_1h: 0,
                    output: 2_000,
                    thought: 500,
                },
                cost_usd: 1.5,
            },
            DailyTokenBucket {
                day_start_ms: 1_700_586_400_000,
                tokens: TokenBreakdown {
                    fresh_input: 7_000,
                    cache_read: 55_000,
                    cache_write: 5_000,
                    cache_write_5m: 3_000,
                    cache_write_1h: 2_000,
                    output: 2_500,
                    thought: 1_000,
                },
                cost_usd: 3.77,
            },
        ],
        startup_summary: StartupContextSummary {
            mcp_raw_tokens: 11_200,
            claude_effective_tokens: 4_100,
            eager_effective_tokens: 15_300,
            builtins_tokens: 2_800,
            builtins_count: 14,
            skills_catalog_tokens: 450,
            memory_tokens: 650,
            repo_instructions_tokens: 200,
        },
        models: vec![
            ModelUsageRow {
                model_id: "claude-opus-4-6".into(),
                agent: AgentKind::Claude,
                profile_name: Some("Work".into()),
                source: TelemetrySource::ClaudeJsonl,
                billing: BillingKind::SubEquiv,
                sessions: 1,
                turns: 6,
                tokens: TokenBreakdown {
                    fresh_input: 8_000,
                    cache_read: 75_000,
                    cache_write: 8_000,
                    cache_write_5m: 6_000,
                    cache_write_1h: 2_000,
                    output: 3_000,
                    thought: 1_000,
                },
                cost_usd: 4.85,
                cache_saved_usd: 2.10,
                avg_ttft_ms: None,
                avg_tok_per_sec: None,
                extras: ModelNativeExtras {
                    api_calls: 14,
                    subagent_runs: 2,
                    subagent_tokens: 9_000,
                    peak_context_tokens: 82_000,
                    context_window_size: Some(200_000),
                    compactions: 1,
                    native_tool_search_active: Some(true),
                    gateway_deferred_tools: 0,
                    effort: Some("high".into()),
                },
            },
            ModelUsageRow {
                model_id: "moonshotai/kimi-k2.5".into(),
                agent: AgentKind::Opencode,
                profile_name: None,
                source: TelemetrySource::GatewaySse,
                billing: BillingKind::ApiExact,
                sessions: 1,
                turns: 4,
                tokens: TokenBreakdown {
                    fresh_input: 4_000,
                    cache_read: 20_000,
                    cache_write: 0,
                    cache_write_5m: 0,
                    cache_write_1h: 0,
                    output: 1_500,
                    thought: 500,
                },
                cost_usd: 0.42,
                cache_saved_usd: 0.18,
                avg_ttft_ms: Some(380),
                avg_tok_per_sec: Some(64.2),
                extras: ModelNativeExtras::default(),
            },
        ],
        mcp_servers: vec![McpServerUsage {
            connector_id: "con_posthog".into(),
            name: "PostHog".into(),
            enabled: true,
            is_builtin: false,
            workspace_count: 2,
            tools_enabled: 1,
            tools_total: 1,
            raw_schema_bytes: 42_800,
            raw_schema_tokens: 10_600,
            effective_eager_tokens: 42_400,
            eager_turns: 4,
            claude_native_deferred: true,
            runtime_payload_tokens: 3_200,
            calls: 2,
            errors: 0,
            denials: 0,
            truncated: 0,
            p50_latency_ms: Some(310),
            p95_latency_ms: Some(520),
            delivery_mode: McpDeliveryMode::Auto,
            per_harness: vec![
                HarnessDeliveryStatus {
                    agent: AgentKind::Claude,
                    status: "Native Tool Search".into(),
                    eager: false,
                },
                HarnessDeliveryStatus {
                    agent: AgentKind::Opencode,
                    status: "Eager (billed API)".into(),
                    eager: true,
                },
            ],
            tools: vec![McpToolUsage {
                name: "exec".into(),
                exposed_name: "posthog__exec".into(),
                kind: ToolKind::Read,
                policy: ToolPolicy::Auto,
                raw_schema_bytes: 42_800,
                raw_schema_tokens: 10_600,
                calls: 2,
                errors: 0,
                denials: 0,
                truncated: 0,
                payload_tokens: 3_200,
                avg_payload_tokens: 1_600,
                p50_latency_ms: Some(310),
            }],
        }],
        sandbox_tools: vec![ToolPayloadRow {
            name: "Bash".into(),
            connector_name: None,
            is_mcp: false,
            calls: 12,
            payload_tokens: 8_400,
            avg_payload_tokens: 700,
            truncated: 1,
            errors: 0,
            p50_latency_ms: Some(140),
        }],
        heaviest_tools: vec![ToolPayloadRow {
            name: "posthog__exec".into(),
            connector_name: Some("PostHog".into()),
            is_mcp: true,
            calls: 2,
            payload_tokens: 3_200,
            avg_payload_tokens: 1_600,
            truncated: 0,
            errors: 0,
            p50_latency_ms: Some(310),
        }],
        mcp_alerts: vec![McpAlert {
            connector_id: "con_posthog".into(),
            name: "PostHog".into(),
            kind: McpAlertKind::HeavyEager,
            raw_schema_tokens: 10_600,
            raw_schema_bytes: 42_800,
            eager_turns: 4,
            eager_tokens: 42_400,
            calls: 2,
            summary: "PostHog exposes 1 tool (~10.6K tokens). Sent eagerly across 4 non-deferred turns.".into(),
        }],
        mcp_total_calls: 2,
        mcp_ok_calls: 2,
        mcp_errors: 0,
        mcp_denials: 0,
        mcp_truncated: 0,
        mcp_p50_latency_ms: Some(310),
        mcp_p95_latency_ms: Some(520),
        mcp_runtime_payload_tokens: 3_200,
        sandbox_runtime_payload_tokens: 8_400,
        deferral_policy: McpDeferralPolicy::default(),
        workspaces: vec![WorkspaceContextBudget {
            workspace_id: "ws_relay".into(),
            name: "Relay".into(),
            scratch: false,
            sessions: 2,
            mcp_raw_tokens: 10_600,
            builtins_tokens: 2_800,
            skills_catalog_tokens: 450,
            memory_tokens: 650,
            memory_topics: 3,
            memory_reads: 2,
            memory_read_tokens: 1_100,
            repo_instruction_file: Some("CLAUDE.md".into()),
            repo_instruction_bytes: 940,
            repo_instruction_tokens: 200,
        }],
        skills: vec![SkillUsageRow {
            skill_id: "agents:apple-design".into(),
            name: "apple-design".into(),
            scope: "All workspaces".into(),
            is_project: false,
            catalog_tokens: 120,
            body_tokens: 2_100,
            file_count: 3,
            total_bytes: 12_400,
            invocations: 1,
            loaded_tokens: 2_100,
            catalog_x_turns: 1_200,
        }],
        sessions_list: vec![SessionUsageSummary {
            session_id: "ses_u1".into(),
            workspace_id: "ws_relay".into(),
            workspace_name: "Relay".into(),
            title: "Deep usage forensics".into(),
            agent: AgentKind::Claude,
            model_id: Some("claude-opus-4-6".into()),
            profile_name: Some("Work".into()),
            state: SessionState::Idle,
            created_at: 1_700_590_000_000,
            active_ms: 48_000,
            wait_ms: 4_000,
            turns: 6,
            tokens: TokenBreakdown {
                fresh_input: 8_000,
                cache_read: 75_000,
                cache_write: 8_000,
                cache_write_5m: 6_000,
                cache_write_1h: 2_000,
                output: 3_000,
                thought: 1_000,
            },
            cost_usd: 4.85,
            billing: BillingKind::SubEquiv,
            source: TelemetrySource::ClaudeJsonl,
            is_automation: false,
            subagent_count: 1,
            cache_busts: 1,
            compactions: 1,
            rewound_tokens: 4_800,
            rewound_count: 1,
            pr_number: Some(42),
        }],
    }
}

fn sample_session_detail(summary: SessionUsageSummary) -> SessionUsageDetail {
    SessionUsageDetail {
        summary,
        effort: Some("high".into()),
        api_calls: 14,
        peak_context_tokens: 82_000,
        context_window_size: Some(200_000),
        avg_tok_per_sec: Some(58.4),
        avg_ttft_ms: Some(410),
        startup_baseline_tokens: 4_100,
        turns: vec![
            TurnUsagePoint {
                turn_index: 1,
                prompt_seq: 1,
                ts: 1_700_590_100_000,
                duration_ms: 6_000,
                context_tokens: 18_000,
                tokens: TokenBreakdown {
                    fresh_input: 4_000,
                    cache_read: 10_000,
                    cache_write: 4_000,
                    cache_write_5m: 4_000,
                    cache_write_1h: 0,
                    output: 800,
                    thought: 200,
                },
                model_id: Some("claude-opus-4-6".into()),
                stop_reason: "end_turn".into(),
                cache_bust: false,
                compaction_drop_tokens: 0,
            },
            TurnUsagePoint {
                turn_index: 2,
                prompt_seq: 5,
                ts: 1_700_590_200_000,
                duration_ms: 9_000,
                context_tokens: 42_000,
                tokens: TokenBreakdown {
                    fresh_input: 4_000,
                    cache_read: 0,
                    cache_write: 4_000,
                    cache_write_5m: 2_000,
                    cache_write_1h: 2_000,
                    output: 1_200,
                    thought: 300,
                },
                model_id: Some("claude-opus-4-6".into()),
                stop_reason: "end_turn".into(),
                cache_bust: true,
                compaction_drop_tokens: 0,
            },
        ],
        tool_payloads: vec![ToolPayloadRow {
            name: "posthog__exec".into(),
            connector_name: Some("PostHog".into()),
            is_mcp: true,
            calls: 2,
            payload_tokens: 3_200,
            avg_payload_tokens: 1_600,
            truncated: 0,
            errors: 0,
            p50_latency_ms: Some(310),
        }],
        subagents: vec![SubagentUsageRow {
            call_id: "sub_1".into(),
            description: "Explore usage schema".into(),
            agent_type: "Explore".into(),
            model_id: Some("claude-haiku-4-5".into()),
            tool_calls: 5,
            duration_ms: 4_200,
            tokens: 9_000,
            report_tokens: 650,
        }],
        side_questions_count: 1,
        side_and_title_tokens: 500,
        internals: SessionInternals {
            tools_total: 14,
            tools_ok: 13,
            tools_failed: 1,
            tools_denied: 0,
            tools_truncated: 1,
            p50_tool_ms: Some(180),
            p95_tool_ms: Some(520),
            avg_approval_wait_ms: Some(2_000),
            sandbox_denials: 0,
            net_denied: 1,
            allowed_hosts_count: 2,
            is_fork: false,
            checkpoints_count: 3,
            prompts_queued: 1,
            prompts_dropped: 0,
            events_count: 84,
            cgroup_current_bytes: Some(128 * 1024 * 1024),
            cgroup_peak_bytes: Some(210 * 1024 * 1024),
            cgroup_limit_bytes: Some(2 * 1024 * 1024 * 1024),
            cgroup_oom_kills: Some(0),
            cgroup_cpu_ms: Some(14_200),
            worktree_bytes: Some(18 * 1024 * 1024),
        },
    }
}

#[test]
fn settings_usage_renders_all_subtabs_in_mac_and_gnome() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("home", look, (1280.0, 820.0));
        let report = sample_usage_report();
        let detail = sample_session_detail(report.sessions_list[0].clone());
        ui.update(move |s, _| {
            if let Some(info) = s.info.as_mut() {
                info.protocol_version = PROTOCOL_VERSION;
            }
            s.admin = true;
            s.usage = Some(report.clone());
            s.usage_sel_session = Some("ses_u1".into());
            s.usage_session_detail = Some(detail.clone());
            s.settings = Some(Tab::Usage);
            s.usage_subtab = UsageSubTab::Overview;
        });
        ui.frame(0.016);
        assert!(ui.find("usage-kpi-tokens").is_some(), "overview kpis missing on {look:?}");
        assert!(ui.find("usage-models-table").is_some());

        // Switch to MCP & Tools and check admin deferral CTA + policy card
        ui.update(|s, _| s.usage_subtab = UsageSubTab::McpTools);
        ui.frame(0.016);
        assert!(ui.find("usage-mcp-alert-banner").is_some());
        assert!(ui.find("usage-auto-defer").is_some(), "admin should see Auto-Defer CTA");
        assert!(ui.find("usage-defer-eager-toggle").is_some(), "admin should see deferral toggle");

        // Switch to Skills & Context
        ui.update(|s, _| s.usage_subtab = UsageSubTab::SkillsContext);
        ui.frame(0.016);
        assert!(ui.find("usage-ws-budgets").is_some());
        assert!(ui.find("usage-skills-table").is_some());

        // Switch to Sessions & Technical
        ui.update(|s, _| s.usage_subtab = UsageSubTab::Sessions);
        ui.frame(0.016);
        assert!(ui.find("usage-sessions-list").is_some());
        assert!(ui.find("usage-session-curve").is_some());
        assert!(ui.find("usage-session-internals").is_some());
    }
}

#[test]
fn non_admin_remote_desktop_cannot_mutate_usage_deferral_or_connector_delivery() {
    let mut ui = ui_scene("home", Look::Mac, (1280.0, 820.0));
    let report = sample_usage_report();
    ui.update(move |s, _| {
        if let Some(info) = s.info.as_mut() {
            info.protocol_version = PROTOCOL_VERSION;
        }
        s.admin = false;
        s.usage = Some(report.clone());
        s.settings = Some(Tab::Usage);
        s.usage_subtab = UsageSubTab::McpTools;
    });
    ui.frame(0.016);

    // Non-admin must NOT see mutating deferral controls.
    assert!(ui.find("usage-mcp-alert-banner").is_some(), "alert banner is read-only and still visible");
    assert!(ui.find("usage-auto-defer").is_none(), "non-admin must not get Auto-Defer CTA");
    assert!(ui.find("usage-defer-eager-toggle").is_none(), "non-admin must not get deferral switch");
    assert!(ui.find("usage-policy-claude").is_none(), "non-admin must not get Claude policy picker");
    assert!(ui.find("usage-deliv-con_posthog").is_none(), "non-admin must not get delivery picker");

    // Inline Connectors footprint renders cleanly for non-admin too.
    ui.update(|s, _| {
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_gh".into());
    });
    ui.frame(0.016);
    assert!(ui.find("conn-footprint-con_gh").is_some());
    assert!(ui.find("conn-view-usage-con_gh").is_some());
}

#[test]
fn home_tokens_card_opens_settings_usage() {
    let mut ui = ui_scene("home", Look::Mac, (1280.0, 820.0));
    ui.update(|s, _| {
        if let Some(info) = s.info.as_mut() {
            info.protocol_version = PROTOCOL_VERSION;
        }
    });
    ui.frame(0.016);
    let (x, y) = ui.find("home-tokens").expect("home-tokens card rendered");
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.016);
    assert!(ui_state(&mut ui, |s| s.settings == Some(Tab::Usage) && s.usage_subtab == UsageSubTab::Overview));
}

#[test]
fn settings_dropdowns_open_in_window_menu_on_linux() {
    let mut ui = ui_scene("home", Look::Gnome, (1280.0, 820.0));
    let report = sample_usage_report();
    ui.update(move |s, _| {
        if let Some(info) = s.info.as_mut() {
            info.protocol_version = PROTOCOL_VERSION;
        }
        s.usage = Some(report.clone());
        s.settings = Some(Tab::Usage);
        s.usage_subtab = UsageSubTab::Overview;
    });
    ui.frame(0.016);

    // Click the agent filter dropdown.
    let (ax, ay) = ui.find("usage-filter-agent").expect("agent filter button");
    ui.pointer_down(ax, ay);
    ui.pointer_up(ax, ay);
    ui.frame(0.016);

    if rune::popup_menu_supported() {
        // Native menu platforms queue a native popup menu rather than cycling.
        assert!(ui.popup_menu().is_some());
        ui.resolve_popup(Some("codex")).unwrap();
        ui.frame(0.016);
        assert!(ui_state(&mut ui, |s| s.usage_agent == Some(AgentKind::Codex)));
        return;
    }

    // On Linux, clicking opens an in-window dropdown instead of immediately cycling the value.
    assert!(ui_state(&mut ui, |s| s.popup_menu.is_some() && s.usage_agent.is_none()), "dropdown must open without cycling");
    let (cx, cy) = ui.find("popup-menu-item-codex").expect("Codex option visible in dropdown");
    ui.pointer_down(cx, cy);
    ui.pointer_up(cx, cy);
    ui.frame(0.016);
    assert!(ui_state(&mut ui, |s| s.popup_menu.is_none() && s.usage_agent == Some(AgentKind::Codex)), "picking Codex selects it directly and closes the menu");

    // Workspace dropdown opens, and Escape dismisses it without closing Settings.
    let (wx, wy) = ui.find("usage-filter-ws").expect("workspace filter button");
    ui.pointer_down(wx, wy);
    ui.pointer_up(wx, wy);
    ui.frame(0.016);
    assert!(ui.find("popup-menu-item-all").is_some(), "workspace dropdown renders options");
    ui.key(rune::KeyEvent::from(rune::Key::Escape));
    ui.frame(0.016);
    assert!(ui_state(&mut ui, |s| s.popup_menu.is_none() && s.settings == Some(Tab::Usage)), "Escape closes only the dropdown, not Settings");

    // Connectors policy picker opens a dropdown too.
    ui.update(|s, _| {
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_gh".into());
    });
    ui.frame(0.016);
    let (px, py) = ui.find("pol-con_gh-read").expect("connector read policy picker");
    ui.pointer_down(px, py);
    ui.pointer_up(px, py);
    ui.frame(0.016);
    assert!(ui.find("popup-menu-item-auto").is_some() && ui.find("popup-menu-item-ask").is_some() && ui.find("popup-menu-item-disabled").is_some(), "connector policy dropdown renders all policies");
    ui.key(rune::KeyEvent::from(rune::Key::Escape));
    ui.frame(0.016);
    assert!(ui_state(&mut ui, |s| s.popup_menu.is_none() && s.settings == Some(Tab::Connectors)));

    // Workspaces default-login picker opens a dropdown too.
    let ws_id = ui.state.workspaces.first().expect("demo workspace").workspace_id.clone();
    let ws_id2 = ws_id.clone();
    ui.update(move |s, _| {
        s.settings = Some(Tab::Workspaces);
        s.sel_ws = Some(ws_id2.clone());
    });
    ui.frame(0.016);
    let (lx, ly) = ui.find(&format!("default-login-{ws_id}")).expect("workspace default-login picker");
    ui.pointer_down(lx, ly);
    ui.pointer_up(lx, ly);
    ui.frame(0.016);
    assert!(ui.find("popup-menu-item-none").is_some(), "workspace default-login dropdown renders options");
    ui.key(rune::KeyEvent::from(rune::Key::Escape));
    ui.frame(0.016);
    assert!(ui_state(&mut ui, |s| s.popup_menu.is_none() && s.settings == Some(Tab::Workspaces)));
}

#[test]
fn sessions_sort_stays_in_sidebar_and_internals_cells_never_overlap() {
    let report = sample_usage_report();
    let mut detail = sample_session_detail(report.sessions_list[0].clone());
    detail.internals.tools_total = 335;
    detail.internals.tools_ok = 333;
    detail.internals.tools_failed = 2;
    detail.internals.tools_denied = 8;
    detail.internals.sandbox_denials = 4;
    detail.internals.net_denied = 1;
    detail.internals.allowed_hosts_count = 30;
    detail.internals.checkpoints_count = 10;
    detail.internals.events_count = 774;

    for look in [Look::Gnome, Look::Mac] {
        for width in [1280.0, 920.0] {
            let mut ui = ui_scene("home", look, (width, 1600.0));
            let r = report.clone();
            let d = detail.clone();
            ui.update(move |s, _| {
                if let Some(info) = s.info.as_mut() {
                    info.protocol_version = PROTOCOL_VERSION;
                }
                s.usage = Some(r.clone());
                s.usage_session_detail = Some(d.clone());
                s.usage_sel_session = Some("ses_a".into());
                s.settings = Some(Tab::Usage);
                s.usage_subtab = UsageSubTab::Sessions;
                s.usage_session_sort = crate::model::SessionUsageSort::CacheMiss;
            });
            ui.frame(0.016);
            ui.frame(0.016);

            let els = ui.elements();
            let list = els.iter().find(|e| e.key.as_deref() == Some("usage-sessions-list")).expect("sessions sidebar");
            let sort = els.iter().find(|e| e.key.as_deref() == Some("usage-sess-sort")).expect("sort button");
            assert!(
                sort.rect[0] >= list.rect[0] - 0.5 && sort.rect[0] + sort.rect[2] <= list.rect[0] + list.rect[2] + 0.5,
                "{look:?} {width}: sort {:?} overflows sessions sidebar {:?}",
                sort.rect,
                list.rect
            );

            let card = els.iter().find(|e| e.key.as_deref() == Some("usage-session-internals")).expect("internals card");
            let keys = [
                "usage-int-tools",
                "usage-int-latency",
                "usage-int-sandbox",
                "usage-int-git",
                "usage-int-queue",
                "usage-int-ram",
                "usage-int-cpu",
                "usage-int-disk",
            ];
            let cells: Vec<_> = keys
                .iter()
                .map(|k| els.iter().find(|e| e.key.as_deref() == Some(*k)).unwrap_or_else(|| panic!("{k} missing")))
                .collect();
            for c in &cells {
                assert!(
                    c.rect[0] >= card.rect[0] - 0.5 && c.rect[0] + c.rect[2] <= card.rect[0] + card.rect[2] + 0.5,
                    "{look:?} {width}: cell {:?} ({:?}) spills outside internals card {:?}",
                    c.key,
                    c.rect,
                    card.rect
                );
                for child in els.iter().filter(|e| e.path.starts_with(&format!("{}/", c.path))) {
                    assert!(
                        child.rect[0] >= c.rect[0] - 0.5 && child.rect[0] + child.rect[2] <= c.rect[0] + c.rect[2] + 0.5,
                        "{look:?} {width}: text {:?} ({:?}) spills outside cell {:?} ({:?})",
                        child.text,
                        child.rect,
                        c.key,
                        c.rect
                    );
                }
            }
            for i in 0..cells.len() {
                for j in (i + 1)..cells.len() {
                    let a = cells[i].rect;
                    let b = cells[j].rect;
                    let overlap_x = a[0] + a[2] > b[0] + 0.5 && b[0] + b[2] > a[0] + 0.5;
                    let overlap_y = a[1] + a[3] > b[1] + 0.5 && b[1] + b[3] > a[1] + 0.5;
                    assert!(
                        !(overlap_x && overlap_y),
                        "{look:?} {width}: internals cells {:?} ({a:?}) and {:?} ({b:?}) overlap",
                        cells[i].key,
                        cells[j].key
                    );
                }
            }
        }
    }

    // Clicking the sort dropdown opens its menu and selects Cost directly.
    let mut ui = ui_scene("home", Look::Gnome, (1280.0, 900.0));
    ui.update(move |s, _| {
        if let Some(info) = s.info.as_mut() {
            info.protocol_version = PROTOCOL_VERSION;
        }
        s.usage = Some(report.clone());
        s.settings = Some(Tab::Usage);
        s.usage_subtab = UsageSubTab::Sessions;
    });
    ui.frame(0.016);
    let (sx, sy) = ui.find("usage-sess-sort").expect("sort button");
    ui.pointer_down(sx, sy);
    ui.pointer_up(sx, sy);
    ui.frame(0.016);
    if rune::popup_menu_supported() {
        ui.resolve_popup(Some("cost")).unwrap();
    } else {
        let (cx, cy) = ui.find("popup-menu-item-cost").expect("Cost sort option");
        ui.pointer_down(cx, cy);
        ui.pointer_up(cx, cy);
    }
    ui.frame(0.016);
    assert!(ui_state(&mut ui, |s| s.usage_session_sort == crate::model::SessionUsageSort::Cost));
}

#[test]
fn rpc_errors_stop_loading_spinners_and_preserve_other_skills() {
    use crate::bridge;
    use crate::tests::demo;
    use agenthost_proto::jsonrpc::RpcError;
    let mut app = demo("home");
    if let Some(info) = app.info.as_mut() {
        info.protocol_version = PROTOCOL_VERSION;
    }

    // Usage report and session forensics errors surface instead of spinning forever.
    app.usage = None;
    app.refresh_usage();
    let ug = app.usage_gen;
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::Usage(ug),
        result: Err(RpcError::internal("db locked")),
    });
    assert_eq!(app.usage_error.as_deref(), Some("db locked"));

    app.select_usage_session("ses_x".into());
    let sg = app.usage_session_gen;
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::UsageSession(sg, "ses_x".into()),
        result: Err(RpcError::internal("session gone")),
    });
    assert_eq!(app.usage_session_error.as_deref(), Some("session gone"));

    // Late SkillContents error for a different skill does not wipe the currently shown skill.
    let mut app = demo("settings-skills");
    let shown = app.shown_skill().unwrap().skill_id.clone();
    assert!(app.skill_contents.as_ref().is_some_and(|c| c.skill_id == shown));
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::SkillContents("other-skill".into()),
        result: Err(RpcError::internal("missing")),
    });
    assert!(app.skill_contents.as_ref().is_some_and(|c| c.skill_id == shown));
    assert!(app.skill_contents_error.is_none());

    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::SkillContents(shown.clone()),
        result: Err(RpcError::internal("unreadable")),
    });
    assert!(app.skill_contents.is_none());
    assert_eq!(app.skill_contents_error, Some((shown, "unreadable".into())));

    // AutomationRuns error records runs_error instead of staying stuck on "Loading…".
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::AutomationRuns("auto_1".into()),
        result: Err(RpcError::internal("timeout")),
    });
    assert_eq!(app.runs_error.get("auto_1").map(String::as_str), Some("timeout"));
}

#[test]
fn oauth_retry_from_error_survives_stale_refresh_and_batch_mic_resets_on_disconnect() {
    use crate::bridge;
    use crate::tests::demo;
    use serde_json::json;
    let mut app = demo("settings-connectors");
    let cid = app.connectors[0].connector_id.clone();
    app.connectors[0].auth = ConnectorAuth::Oauth;
    app.connectors[0].status = "error".into();

    // Retry OAuth from `"error"`: refresh while `CONNECTOR_SIGN_IN` is in flight must not abort it.
    app.sign_in(&cid);
    let stale_list = serde_json::to_value(&app.connectors).unwrap();
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::Connectors, result: Ok(stale_list.clone()) });
    assert!(app.signing_in.contains_key(&cid), "in-flight sign_in must survive refresh");

    // Once `authorize_url` arrives, a stale `"error"` list still must not kill the retry.
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::SignIn(cid.clone()),
        result: Ok(json!({"authorize_url": "https://example.test/auth", "status": "waiting_for_browser"})),
    });
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::Connectors, result: Ok(stale_list) });
    assert!(app.signing_in.contains_key(&cid), "stale error snapshot must not kill retry");

    // Once the host reports `"needs_sign_in"`, a later `"ok"` settles sign-in cleanly.
    let mut waiting = app.connectors.clone();
    waiting[0].status = "needs_sign_in".into();
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::Connectors,
        result: Ok(serde_json::to_value(&waiting).unwrap()),
    });
    assert!(app.signing_in.contains_key(&cid));
    assert!(!app.signing_in_awaiting_reset.contains(&cid));

    waiting[0].status = "ok".into();
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::Connectors,
        result: Ok(serde_json::to_value(&waiting).unwrap()),
    });
    assert!(!app.signing_in.contains_key(&cid));

    // Batch dictation (`Mic::Transcribing` with `live == None`) resets cleanly on disconnect.
    app.mic = crate::model::Mic::Transcribing;
    app.live = None;
    app.send_after_dictation = true;
    app.mic_describe = true;
    app.apply(bridge::FromHost::Disconnected("lost".into()));
    assert!(matches!(app.mic, crate::model::Mic::Idle));
    assert!(!app.send_after_dictation);
    assert!(!app.mic_describe);
}
