//! Deep token usage, context overhead, MCP/skills attribution, and session
//! forensics (`usage.get`, `usage.session`, `usage.set_deferral`).

pub mod native;
pub mod pricing;
pub mod quotas;
pub mod tokenizer;

use crate::ctx::Ctx;
use crate::mcp::{deferral_policy, exposed_name, slug, DEFERRAL_POLICY_KEY};
use crate::store::{ConnectorRow, GatewayRequestRow};
use crate::util::now_ms;
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const HEAVY_EAGER_ALERT_TOKENS: u64 = 2_500;
const DEAD_WEIGHT_ALERT_TOKENS: u64 = 500;
const MAX_WORKTREE_SCAN_FILES: usize = 4_000;

/// Unpack a raw ACP / provider `usage` JSON object into a full 5-way
/// [`TokenBreakdown`], preserving cache writes and thinking tokens.
pub fn parse_usage_breakdown(v: &Value) -> TokenBreakdown {
    let Some(obj) = v.as_object() else {
        return TokenBreakdown::default();
    };
    let get = |keys: &[&str]| -> u64 {
        keys.iter()
            .find_map(|k| obj.get(*k).and_then(Value::as_u64))
            .unwrap_or(0)
    };
    let raw_in = get(&["inputTokens", "input_tokens", "prompt_tokens"]);
    let raw_out = get(&["outputTokens", "output_tokens", "completion_tokens"]);
    let cache_read = get(&[
        "cachedReadTokens",
        "cached_read_tokens",
        "cacheReadInputTokens",
        "cache_read_input_tokens",
        "cached_tokens",
    ])
    .max(
        obj.get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    );
    let cache_write = get(&[
        "cachedWriteTokens",
        "cached_write_tokens",
        "cacheCreationInputTokens",
        "cache_creation_input_tokens",
    ]);
    let cache_write_5m = obj
        .get("cache_creation")
        .and_then(|c| c.get("ephemeral_5m_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write_1h = obj
        .get("cache_creation")
        .and_then(|c| c.get("ephemeral_1h_input_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thought = get(&[
        "thoughtTokens",
        "thought_tokens",
        "reasoningTokens",
        "reasoning_tokens",
    ])
    .max(
        obj.get("completion_tokens_details")
            .and_then(|d| d.get("reasoning_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    );
    let raw_total = get(&["totalTokens", "total_tokens"]);

    let in_includes_cached = if cache_read == 0 {
        false
    } else if raw_total > 0 {
        let sum_included = raw_in.saturating_add(raw_out).saturating_add(thought);
        let sum_excluded = sum_included
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        raw_total.abs_diff(sum_included) <= raw_total.abs_diff(sum_excluded) && raw_in >= cache_read
    } else {
        raw_in >= cache_read
    };

    let fresh_input = if in_includes_cached {
        raw_in.saturating_sub(cache_read).saturating_sub(cache_write)
    } else {
        raw_in
    };

    // Determine whether `thought` is already folded into `raw_out`.
    let output = if thought > 0 && raw_total > 0 {
        let base = fresh_input
            .saturating_add(cache_read)
            .saturating_add(cache_write)
            .saturating_add(raw_out);
        if raw_total.abs_diff(base.saturating_add(thought)) < raw_total.abs_diff(base) {
            raw_out
        } else {
            raw_out.saturating_sub(thought)
        }
    } else {
        raw_out
    };

    TokenBreakdown {
        fresh_input,
        cache_read,
        cache_write: cache_write.max(cache_write_5m.saturating_add(cache_write_1h)),
        cache_write_5m,
        cache_write_1h,
        output,
        thought,
    }
}

/// Persist host-wide harness-aware MCP deferral policy (`usage.set_deferral`, admin only).
pub fn set_deferral(ctx: &Ctx, policy: McpDeferralPolicy) -> Result<McpDeferralPolicy, RpcError> {
    if policy.claude_tool_search_pct > 100 {
        return Err(RpcError::invalid_params(
            "claude_tool_search_pct must be between 0 and 100",
        ));
    }
    ctx.store
        .setting_set(DEFERRAL_POLICY_KEY, &policy)
        .map_err(|e| RpcError::internal(e.to_string()))?;
    ctx.audit.log(
        "usage.set_deferral",
        json!({
            "claude_tool_search_pct": policy.claude_tool_search_pct,
            "defer_eager_harnesses": policy.defer_eager_harnesses,
            "eager_tool_threshold_tokens": policy.eager_tool_threshold_tokens,
            "eager_total_budget_tokens": policy.eager_total_budget_tokens,
        }),
    );
    Ok(policy)
}

/// Compute the full usage report (`usage.get`).
pub fn get(ctx: &Ctx, builtin_defs: &[Value], p: &UsageParams) -> Result<UsageReport, RpcError> {
    let internal = |e: anyhow::Error| RpcError::internal(e.to_string());
    if p.days > MAX_STATS_DAYS {
        return Err(RpcError::invalid_params(format!(
            "at most {MAX_STATS_DAYS} days"
        )));
    }
    let now = now_ms();
    if p.since.is_some_and(|s| s > now) {
        return Err(RpcError::invalid_params("since is in the future"));
    }

    let all_sessions = ctx.store.session_list(None).map_err(internal)?;
    let workspaces = ctx.store.workspace_list_all().map_err(internal)?;
    let profiles = ctx.store.profile_list().map_err(internal)?;
    let connector_rows = ctx.store.connector_list().map_err(internal)?;
    let policy = deferral_policy(&ctx.store);
    let skill_list = crate::skills::list_for(ctx, None).unwrap_or_default();

    let before_from = p.since.map(|s| s - (now - s));
    let events = ctx.store.usage_events(before_from).map_err(internal)?;
    let gateway_reqs = ctx
        .store
        .gateway_requests_since(before_from)
        .map_err(internal)?;

    let ws_map: HashMap<&str, &Workspace> = workspaces
        .iter()
        .map(|w| (w.workspace_id.as_str(), w))
        .collect();
    let profile_map: HashMap<&str, &AgentProfile> = profiles
        .iter()
        .map(|pr| (pr.profile_id.as_str(), pr))
        .collect();

    // Filter sessions by workspace / agent when requested.
    let sessions: Vec<&Session> = all_sessions
        .iter()
        .filter(|s| {
            p.workspace_id
                .as_deref()
                .is_none_or(|w| s.workspace_id == w)
                && p.agent.is_none_or(|a| s.agent == a)
        })
        .collect();
    let session_map: HashMap<&str, &Session> = sessions
        .iter()
        .map(|s| (s.session_id.as_str(), *s))
        .collect();

    // Group events and gateway requests per session (filtered to matching sessions).
    let mut events_by_session: HashMap<&str, Vec<&Event>> = HashMap::new();
    for ev in &events {
        if session_map.contains_key(ev.session_id.as_str()) {
            events_by_session
                .entry(ev.session_id.as_str())
                .or_default()
                .push(ev);
        }
    }
    let mut gw_by_session: HashMap<&str, Vec<&GatewayRequestRow>> = HashMap::new();
    for g in &gateway_reqs {
        if session_map.contains_key(g.session_id.as_str()) {
            gw_by_session
                .entry(g.session_id.as_str())
                .or_default()
                .push(g);
        }
    }

    let since = p.since;
    let in_current = |ts: i64| since.is_none_or(|s| ts >= s);
    let in_prior = |ts: i64| match (since, before_from) {
        (Some(s), Some(bf)) => ts >= bf && ts < s,
        _ => false,
    };

    // Prepare daily buckets.
    let days = if p.day_start.is_some() {
        p.days as usize
    } else {
        0
    };
    let mut daily: Vec<DailyTokenBucket> = (0..days)
        .map(|i| {
            let offset_days = (days - 1 - i) as i64;
            DailyTokenBucket {
                day_start_ms: p.day_start.unwrap_or(now) - offset_days * DAY_MS,
                tokens: TokenBreakdown::default(),
                cost_usd: 0.0,
            }
        })
        .collect();
    let mut add_daily = |ts: i64, tok: &TokenBreakdown, cost: f64| {
        if let Some(day_start) = p.day_start {
            if days == 0 {
                return;
            }
            let back = if ts >= day_start {
                0
            } else {
                (day_start - ts - 1) / DAY_MS + 1
            };
            if (back as usize) < days {
                let idx = days - 1 - back as usize;
                daily[idx].tokens.add(tok);
                daily[idx].cost_usd += cost;
            }
        }
    };

    // Precompute connector tool policies and exact schema sizes.
    let mut connector_policies: HashMap<String, Vec<(String, ToolPolicy)>> = HashMap::new();
    for c in &connector_rows {
        let pols = ctx.store.tool_policies(&c.connector_id).unwrap_or_default();
        connector_policies.insert(c.connector_id.clone(), pols);
    }

    // Measure built-in tools once.
    let builtin_tool_sizes: Vec<(String, u64, u64)> = builtin_defs
        .iter()
        .map(|v| {
            let name = v["name"].as_str().unwrap_or("builtin").to_string();
            let (b, t) = tokenizer::tool_value_size(v);
            (name, b, t)
        })
        .collect();
    let builtins_count = builtin_tool_sizes.len() as u32;
    let builtins_bytes: u64 = builtin_tool_sizes.iter().map(|(_, b, _)| *b).sum();
    let builtins_tokens: u64 = builtin_tool_sizes.iter().map(|(_, _, t)| *t).sum();

    // Connectors lookup by slug / id for tool attribution.
    let mut slug_to_connector: HashMap<String, &ConnectorRow> = HashMap::new();
    for c in &connector_rows {
        slug_to_connector.insert(slug(&c.name), c);
    }

    // Aggregates across the current period.
    let mut total_tokens = TokenBreakdown::default();
    let mut prior_tokens = TokenBreakdown::default();
    let mut warm_input = 0u64;
    let mut warm_cache_read = 0u64;
    let mut cold_input = 0u64;
    let mut cold_cache_read = 0u64;
    let mut total_cache_busts = 0u32;

    let mut billed_usd = 0.0f64;
    let mut billed_cache_saved_usd = 0.0f64;
    let mut billed_sources_set: HashSet<String> = HashSet::new();
    let mut sub_equiv_usd = 0.0f64;
    let mut sub_cache_saved_usd = 0.0f64;
    let mut interactive_equiv_usd = 0.0f64;
    let mut automation_equiv_usd = 0.0f64;

    let mut rewound_tokens_total = 0u64;
    let mut rewound_count_total = 0u32;
    let mut cancelled_error_tokens = 0u64;
    let mut background_tokens = 0u64;

    let mut active_sessions = 0u32;
    let mut interactive_sessions = 0u32;
    let mut automation_sessions = 0u32;
    let mut total_turns = 0u32;

    // Per-(model, agent, profile) aggregation.
    #[derive(Default)]
    struct ModelAgg {
        source: TelemetrySource,
        billing: BillingKind,
        sessions: u32,
        turns: u32,
        tokens: TokenBreakdown,
        cost_usd: f64,
        cache_saved_usd: f64,
        ttft_sum: u64,
        ttft_n: u64,
        tps_sum: f64,
        tps_n: u64,
        extras: ModelNativeExtras,
    }
    let mut model_aggs: HashMap<(String, AgentKind, Option<String>), ModelAgg> = HashMap::new();

    // Per-connector & per-tool runtime telemetry.
    #[derive(Default)]
    struct ToolAgg {
        calls: u32,
        errors: u32,
        denials: u32,
        truncated: u32,
        payload_tokens: u64,
        latencies_ms: Vec<i64>,
    }
    let mut mcp_tool_aggs: HashMap<(String, String), ToolAgg> = HashMap::new();
    let mut sandbox_tool_aggs: HashMap<String, ToolAgg> = HashMap::new();
    let mut connector_eager_turns: HashMap<String, (u32, u64)> = HashMap::new();
    let mut connector_claude_deferred: HashSet<String> = HashSet::new();

    // Per-workspace session/memory-read counters.
    let mut ws_session_counts: HashMap<String, u32> = HashMap::new();
    let mut ws_memory_reads: HashMap<String, (u32, u64)> = HashMap::new();
    let mut ws_turns: HashMap<String, u32> = HashMap::new();

    // Skill invocations & loaded tokens by normalized skill name.
    let mut skill_invocations: HashMap<String, u32> = HashMap::new();

    let mut sessions_list: Vec<SessionUsageSummary> = Vec::new();
    let active_agents_seen: HashSet<AgentKind> = sessions.iter().map(|s| s.agent).collect();

    for &s in &sessions {
        let evs = events_by_session
            .get(s.session_id.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let gws = gw_by_session
            .get(s.session_id.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        // Check whether session has any activity in the selected window (or prior window).
        let created_in_cur = in_current(s.created_at);
        let has_ev_in_cur = evs.iter().any(|e| in_current(e.ts));
        let has_gw_in_cur = gws.iter().any(|g| in_current(g.ts));
        let has_ev_in_prior = evs.iter().any(|e| in_prior(e.ts));

        if !created_in_cur && !has_ev_in_cur && !has_gw_in_cur && !has_ev_in_prior {
            continue;
        }

        // Compute rewound seq mask for this session's events.
        let rewound_seqs = compute_rewound_seqs(evs);

        // Prior period accumulation (from host turn.end events).
        if has_ev_in_prior {
            for ev in evs {
                if ev.kind == EventType::TurnEnd && in_prior(ev.ts) {
                    let tb = parse_usage_breakdown(&ev.payload["usage"]);
                    prior_tokens.add(&tb);
                }
            }
        }

        if !created_in_cur && !has_ev_in_cur && !has_gw_in_cur {
            continue;
        }

        active_sessions += 1;
        let is_automation = s.automation_id.is_some();
        if is_automation {
            automation_sessions += 1;
        } else {
            interactive_sessions += 1;
        }
        *ws_session_counts.entry(s.workspace_id.clone()).or_insert(0) += 1;

        let profile = s
            .profile_id
            .as_deref()
            .and_then(|id| profile_map.get(id).copied());
        let profile_name = profile.map(|pr| pr.name.clone());

        // Attempt agent-native local transcript enrichment (bounded & read-only).
        let native_data = load_native_for_session(ctx, s, profile);

        // Filter gateway requests to current window.
        let cur_gws: Vec<&GatewayRequestRow> =
            gws.iter().copied().filter(|g| in_current(g.ts)).collect();

        // Determine billing kind & highest-fidelity telemetry source.
        let has_exact_gw_cost = cur_gws.iter().any(|g| g.cost_exact && g.cost_usd.is_some());
        let has_gw = !cur_gws.is_empty();
        let source = if s.agent == AgentKind::Claude && native_data.is_some() {
            TelemetrySource::ClaudeJsonl
        } else if s.agent == AgentKind::Codex && native_data.is_some() {
            TelemetrySource::CodexRollout
        } else if has_gw {
            TelemetrySource::GatewaySse
        } else {
            TelemetrySource::Acp
        };

        let billing = if has_exact_gw_cost {
            BillingKind::ApiExact
        } else if has_gw || s.agent == AgentKind::Opencode {
            BillingKind::ApiCalc
        } else {
            BillingKind::SubEquiv
        };

        // Walk current-period events for turns, tools, approvals, rewinds, skills.
        let mut session_turns = 0u32;
        let mut session_active_ms = 0i64;
        let mut session_wait_ms = 0i64;
        let mut session_subagents = 0u32;
        let mut session_cache_busts = 0u32;
        let mut session_rewound_tokens = 0u64;
        let mut session_rewound_count = 0u32;
        let mut session_acp_tokens = TokenBreakdown::default();
        let mut session_model: Option<String> = session_config_model(s);
        let mut session_effort: Option<String> = session_config_effort(s);
        let mut session_acp_cost_usd: Option<f64> = None;

        let mut turn_started_at: HashMap<i64, i64> = HashMap::new();
        let mut approval_asked_at: HashMap<String, i64> = HashMap::new();
        let mut tool_calls_by_id: HashMap<String, (i64, String, Option<String>, bool)> =
            HashMap::new();
        let mut prev_turn_context = 0u64;

        let ws_opt = ws_map.get(s.workspace_id.as_str()).copied();

        for ev in evs {
            if !in_current(ev.ts) {
                continue;
            }
            match ev.kind {
                EventType::SessionState => {
                    if let Some(pseq) = ev.payload["prompt_seq"].as_i64() {
                        turn_started_at.insert(pseq, ev.ts);
                    }
                }
                EventType::Prompt => {
                    if let Some(text) = ev.payload["text"].as_str() {
                        detect_prompt_skills(text, &mut skill_invocations);
                    }
                }
                EventType::SessionRewound => {
                    session_rewound_count += 1;
                }
                EventType::ApprovalRequested => {
                    if let Some(aid) = ev.payload["approval_id"].as_str() {
                        approval_asked_at.insert(aid.to_string(), ev.ts);
                    }
                }
                EventType::ApprovalResolved => {
                    if let Some(aid) = ev.payload["approval_id"].as_str() {
                        if let Some(asked_ts) = approval_asked_at.remove(aid) {
                            session_wait_ms += (ev.ts - asked_ts).max(0);
                        }
                    }
                }
                EventType::ToolCall => {
                    let cid = ev.payload["tool_call_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    let raw_name = ev.payload["tool_name"]
                        .as_str()
                        .or_else(|| ev.payload["name"].as_str())
                        .unwrap_or("tool")
                        .to_string();
                    let source_str = ev.payload["source"].as_str().unwrap_or_default();
                    let is_mcp = source_str == "mcp" || raw_name.contains("__");
                    let connector_id = if is_mcp {
                        resolve_connector_id(&raw_name, &slug_to_connector)
                    } else {
                        None
                    };
                    if ev.payload.get("subagent").is_some_and(|v| !v.is_null()) {
                        session_subagents += 1;
                    }
                    detect_tool_call_skills(&raw_name, &ev.payload["arguments"], &mut skill_invocations);
                    if !cid.is_empty() {
                        tool_calls_by_id.insert(cid, (ev.ts, raw_name.clone(), connector_id.clone(), is_mcp));
                    }
                    if is_mcp {
                        let key = (
                            connector_id.unwrap_or_else(|| BUILTIN_CONNECTOR_ID.to_string()),
                            raw_name,
                        );
                        mcp_tool_aggs.entry(key).or_default().calls += 1;
                    } else {
                        let norm_tool = normalize_sandbox_tool_name(&raw_name);
                        sandbox_tool_aggs.entry(norm_tool).or_default().calls += 1;
                    }
                }
                EventType::ToolResult => {
                    let cid = ev.payload["tool_call_id"].as_str().unwrap_or_default();
                    let status = ev.payload["status"].as_str().unwrap_or("ok");
                    let is_err = status == "failed" || status == "error";
                    let is_denied = status == "denied"
                        || ev.payload["sandbox_denied"].as_bool() == Some(true);
                    let is_trunc = ev.payload["truncated"].as_bool() == Some(true);
                    let payload_toks = estimate_tool_result_tokens(&ev.payload);

                    if let Some((start_ts, raw_name, connector_id, is_mcp)) =
                        tool_calls_by_id.get(cid)
                    {
                        let latency = (ev.ts - *start_ts).max(0);
                        if *is_mcp {
                            let c_id = connector_id
                                .clone()
                                .unwrap_or_else(|| BUILTIN_CONNECTOR_ID.to_string());
                            let agg = mcp_tool_aggs
                                .entry((c_id, raw_name.clone()))
                                .or_default();
                            if is_err {
                                agg.errors += 1;
                            }
                            if is_denied {
                                agg.denials += 1;
                            }
                            if is_trunc {
                                agg.truncated += 1;
                            }
                            agg.payload_tokens += payload_toks;
                            agg.latencies_ms.push(latency);

                            if raw_name == crate::mcp::MEMORY_READ_TOOL
                                || raw_name == crate::mcp::MEMORY_SEARCH_TOOL
                            {
                                let entry =
                                    ws_memory_reads.entry(s.workspace_id.clone()).or_default();
                                entry.0 += 1;
                                entry.1 += payload_toks;
                            }
                        } else {
                            let norm_tool = normalize_sandbox_tool_name(raw_name);
                            let agg = sandbox_tool_aggs.entry(norm_tool).or_default();
                            if is_err {
                                agg.errors += 1;
                            }
                            if is_denied {
                                agg.denials += 1;
                            }
                            if is_trunc {
                                agg.truncated += 1;
                            }
                            agg.payload_tokens += payload_toks;
                            agg.latencies_ms.push(latency);
                        }
                    }
                }
                EventType::SideEnd => {
                    let tb = parse_usage_breakdown(&ev.payload["usage"]);
                    background_tokens += tb.total();
                }
                EventType::TurnEnd => {
                    session_turns += 1;
                    if let Some(pseq) = ev.payload["prompt_seq"].as_i64() {
                        if let Some(start) = turn_started_at.remove(&pseq) {
                            session_active_ms += (ev.ts - start).max(0);
                        }
                    }
                    if let Some(m) = ev.payload["model"].as_str().filter(|x| !x.is_empty()) {
                        session_model = Some(m.to_string());
                    }
                    if let Some(ef) = ev.payload["effort"].as_str().filter(|x| !x.is_empty()) {
                        session_effort = Some(ef.to_string());
                    }
                    if let Some(c) = ev.payload["cost_usd"].as_f64() {
                        *session_acp_cost_usd.get_or_insert(0.0) += c;
                    }
                    let tb = parse_usage_breakdown(&ev.payload["usage"]);
                    let stop = ev.payload["stop_reason"].as_str().unwrap_or("end_turn");
                    let is_rewound = rewound_seqs.contains(&ev.seq);

                    if is_rewound {
                        session_rewound_tokens += tb.total();
                    }
                    if stop == "cancelled" || stop == "error" {
                        cancelled_error_tokens += tb.total();
                    }

                    // Track warm (T2+) vs cold (T1) cache hit rate & cache busts.
                    let turn_in = tb.total_input();
                    if session_turns == 1 {
                        cold_input += turn_in;
                        cold_cache_read += tb.cache_read;
                    } else {
                        warm_input += turn_in;
                        warm_cache_read += tb.cache_read;
                        if prev_turn_context > 4_000 && tb.cache_read == 0 && turn_in > 0 {
                            session_cache_busts += 1;
                        }
                    }
                    let turn_ctx = ev.payload["context_used"]
                        .as_u64()
                        .unwrap_or_else(|| tb.total_input());
                    if turn_ctx > 0 {
                        prev_turn_context = turn_ctx;
                    }

                    session_acp_tokens.add(&tb);

                    // Harness-aware effective eager MCP schema load for this turn.
                    if let Some(ws) = ws_opt {
                        let claude_ts = native_data
                            .as_ref()
                            .and_then(|n| n.native_tool_search_active)
                            .unwrap_or(s.agent == AgentKind::Claude && policy.claude_tool_search_pct > 0);
                        for c in &connector_rows {
                            if !c.enabled || !ws.connectors.contains(&c.connector_id) {
                                continue;
                            }
                            let raw_toks = connector_raw_schema_tokens(c, connector_policies.get(&c.connector_id));
                            let eager = is_connector_eager_on_harness(
                                c,
                                s.agent,
                                &policy,
                                raw_toks,
                                claude_ts,
                            );
                            if eager {
                                let e = connector_eager_turns
                                    .entry(c.connector_id.clone())
                                    .or_default();
                                e.0 += 1;
                                e.1 += raw_toks;
                            } else if s.agent == AgentKind::Claude && claude_ts && c.delivery_mode != McpDeliveryMode::ForceLazy {
                                connector_claude_deferred.insert(c.connector_id.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        total_turns += session_turns;
        *ws_turns.entry(s.workspace_id.clone()).or_insert(0) += session_turns;
        rewound_tokens_total += session_rewound_tokens;
        rewound_count_total += session_rewound_count;
        total_cache_busts += session_cache_busts;

        // Choose highest-fidelity token breakdown for the session (only when viewing
        // full session or when native timestamps match the selected window).
        let (session_tokens, primary_model, session_compactions, subagent_runs_native, subagent_tokens_native, peak_ctx, ctx_win, native_ts_active, api_calls_count) =
            if let Some(ref nd) = native_data {
                let mut filtered_tb = TokenBreakdown::default();
                let mut calls_in_win = 0u32;
                for call in &nd.api_calls {
                    if call.ts_ms.is_none_or(in_current) {
                        filtered_tb.add(&call.tokens);
                        calls_in_win += 1;
                    }
                }
                let use_tb = if !filtered_tb.is_empty() {
                    filtered_tb
                } else {
                    session_acp_tokens.clone()
                };
                (
                    use_tb,
                    nd.primary_model.clone().or(session_model.clone()),
                    nd.compactions,
                    nd.subagent_runs,
                    nd.subagent_tokens,
                    nd.peak_context_tokens,
                    nd.context_window_size,
                    nd.native_tool_search_active,
                    calls_in_win,
                )
            } else if !cur_gws.is_empty() {
                let mut gw_tb = TokenBreakdown::default();
                let mut gw_model = session_model.clone();
                for g in &cur_gws {
                    gw_tb.fresh_input += g.input_tokens;
                    gw_tb.cache_read += g.cached_tokens;
                    gw_tb.output += g.output_tokens;
                    gw_tb.thought += g.reasoning_tokens;
                    if gw_model.is_none() {
                        gw_model = g.model.clone();
                    }
                }
                let use_tb = if !gw_tb.is_empty() {
                    gw_tb
                } else {
                    session_acp_tokens.clone()
                };
                (
                    use_tb,
                    gw_model,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    cur_gws.len() as u32,
                )
            } else {
                (
                    session_acp_tokens.clone(),
                    session_model.clone(),
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    session_turns,
                )
            };

        let model_label = primary_model
            .clone()
            .unwrap_or_else(|| default_model_label(s.agent).to_string());
        let rate = pricing::pricing_for(primary_model.as_deref(), s.agent);
        let (calc_cost, calc_saved) = pricing::compute_cost_and_savings(&session_tokens, rate);

        let exact_gw_sum: f64 = cur_gws.iter().filter_map(|g| g.cost_usd).sum();
        let (session_cost, session_saved) = if has_exact_gw_cost {
            (exact_gw_sum, calc_saved)
        } else if let Some(acp_c) = session_acp_cost_usd.filter(|&c| c > 0.0) {
            (acp_c, calc_saved)
        } else {
            (calc_cost, calc_saved)
        };

        total_tokens.add(&session_tokens);

        match billing {
            BillingKind::ApiExact | BillingKind::ApiCalc => {
                billed_usd += session_cost;
                billed_cache_saved_usd += session_saved;
                if has_gw {
                    for g in &cur_gws {
                        billed_sources_set.insert(format!("{} Gateway", capitalize(&g.gateway)));
                    }
                } else {
                    billed_sources_set.insert(s.agent.display_name().to_string());
                }
            }
            BillingKind::SubEquiv => {
                sub_equiv_usd += session_cost;
                sub_cache_saved_usd += session_saved;
            }
        }
        if is_automation {
            automation_equiv_usd += session_cost;
        } else {
            interactive_equiv_usd += session_cost;
        }

        // Distribute session tokens into daily buckets using turn timestamps (or session created_at).
        let mut distributed = false;
        if let Some(ref nd) = native_data {
            for call in &nd.api_calls {
                if let Some(ts) = call.ts_ms {
                    if in_current(ts) {
                        let (c, _) = pricing::compute_cost_and_savings(&call.tokens, rate);
                        add_daily(ts, &call.tokens, c);
                        distributed = true;
                    }
                }
            }
        }
        if !distributed {
            for ev in evs {
                if ev.kind == EventType::TurnEnd && in_current(ev.ts) {
                    let tb = parse_usage_breakdown(&ev.payload["usage"]);
                    if !tb.is_empty() {
                        let (c, _) = pricing::compute_cost_and_savings(&tb, rate);
                        add_daily(ev.ts, &tb, c);
                        distributed = true;
                    }
                }
            }
        }
        if !distributed && !session_tokens.is_empty() && in_current(s.created_at) {
            add_daily(s.created_at, &session_tokens, session_cost);
        }

        // Update per-(model, agent, profile) row.
        let mkey = (model_label.clone(), s.agent, profile_name.clone());
        let magg = model_aggs.entry(mkey).or_default();
        magg.source = higher_fidelity_source(magg.source, source);
        magg.billing = higher_precision_billing(magg.billing, billing);
        magg.sessions += 1;
        magg.turns += session_turns;
        magg.tokens.add(&session_tokens);
        magg.cost_usd += session_cost;
        magg.cache_saved_usd += session_saved;
        magg.extras.api_calls += api_calls_count;
        magg.extras.subagent_runs += subagent_runs_native.max(session_subagents);
        magg.extras.subagent_tokens += subagent_tokens_native;
        magg.extras.peak_context_tokens = magg.extras.peak_context_tokens.max(peak_ctx);
        if magg.extras.context_window_size.is_none() {
            magg.extras.context_window_size = ctx_win.or(Some(rate.context_window));
        }
        magg.extras.compactions += session_compactions;
        if native_ts_active.is_some() {
            magg.extras.native_tool_search_active = native_ts_active;
        }
        if magg.extras.effort.is_none() {
            magg.extras.effort = session_effort.clone();
        }
        for g in &cur_gws {
            if let Some(ttft) = g.ttft_ms {
                magg.ttft_sum += ttft.max(0) as u64;
                magg.ttft_n += 1;
            }
            if g.duration_ms > 0 && g.output_tokens > 0 {
                let gen_ms = (g.duration_ms - g.ttft_ms.unwrap_or(0)).max(50) as f64;
                magg.tps_sum += g.output_tokens as f64 / (gen_ms / 1000.0);
                magg.tps_n += 1;
            }
        }

        let ws_name = ws_opt
            .map(|w| {
                if w.kind == WorkspaceKind::Scratch {
                    "Quick tasks".to_string()
                } else {
                    w.name.clone()
                }
            })
            .unwrap_or_else(|| s.workspace_id.clone());

        sessions_list.push(SessionUsageSummary {
            session_id: s.session_id.clone(),
            workspace_id: s.workspace_id.clone(),
            workspace_name: ws_name,
            title: s.title.clone().unwrap_or_else(|| s.session_id.clone()),
            agent: s.agent,
            model_id: Some(model_label),
            profile_name,
            state: s.state,
            created_at: s.created_at,
            active_ms: session_active_ms,
            wait_ms: session_wait_ms,
            turns: session_turns,
            tokens: session_tokens,
            cost_usd: session_cost,
            billing,
            source,
            is_automation,
            subagent_count: subagent_runs_native.max(session_subagents),
            cache_busts: session_cache_busts,
            compactions: session_compactions,
            rewound_tokens: session_rewound_tokens,
            rewound_count: session_rewound_count,
            pr_number: s.pull_request.as_ref().map(|pr| pr.number),
        });
    }

    sessions_list.sort_by_key(|a| std::cmp::Reverse(a.tokens.total()));

    // Build ModelUsageRow vec sorted by total tokens descending.
    let mut models: Vec<ModelUsageRow> = model_aggs
        .into_iter()
        .map(|((model_id, agent, profile_name), agg)| ModelUsageRow {
            model_id,
            agent,
            profile_name,
            source: agg.source,
            billing: agg.billing,
            sessions: agg.sessions,
            turns: agg.turns,
            tokens: agg.tokens,
            cost_usd: agg.cost_usd,
            cache_saved_usd: agg.cache_saved_usd,
            avg_ttft_ms: (agg.ttft_n > 0).then(|| agg.ttft_sum / agg.ttft_n),
            avg_tok_per_sec: (agg.tps_n > 0).then(|| agg.tps_sum / agg.tps_n as f64),
            extras: agg.extras,
        })
        .collect();
    models.sort_by_key(|a| std::cmp::Reverse(a.tokens.total()));

    // Build MCP servers list (connectors + AgentOS built-ins) & alerts.
    let mut mcp_servers: Vec<McpServerUsage> = Vec::new();
    let mut mcp_alerts: Vec<McpAlert> = Vec::new();
    let mut all_mcp_latencies: Vec<i64> = Vec::new();
    let mut mcp_total_calls = 0u32;
    let mut mcp_errors = 0u32;
    let mut mcp_denials = 0u32;
    let mut mcp_truncated = 0u32;
    let mut mcp_runtime_payload_tokens = 0u64;
    let mut heaviest_tools: Vec<ToolPayloadRow> = Vec::new();

    let harnesses_for_status: Vec<AgentKind> = {
        let mut h: Vec<AgentKind> = vec![
            AgentKind::Claude,
            AgentKind::Opencode,
            AgentKind::Codex,
            AgentKind::Antigravity,
        ];
        for a in &active_agents_seen {
            if !h.contains(a) && *a != AgentKind::Fake {
                h.push(*a);
            }
        }
        h
    };

    for c in &connector_rows {
        let pols = connector_policies
            .get(&c.connector_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let c_slug = slug(&c.name);
        let ws_count = workspaces
            .iter()
            .filter(|w| w.connectors.contains(&c.connector_id))
            .count() as u32;

        let mut raw_bytes = 0u64;
        let mut raw_tokens = 0u64;
        let mut tools_enabled = 0u32;
        let mut srv_calls = 0u32;
        let mut srv_errors = 0u32;
        let mut srv_denials = 0u32;
        let mut srv_truncated = 0u32;
        let mut srv_payload = 0u64;
        let mut srv_latencies: Vec<i64> = Vec::new();
        let mut tools_out: Vec<McpToolUsage> = Vec::new();

        for t in &c.tools {
            let (eff, _) = c.effective_policy(t, pols);
            let exp = exposed_name(&c_slug, &t.name);
            let (tb, tt) = tokenizer::tool_schema_size(&exp, t.description.as_deref(), &t.definition);
            if eff != ToolPolicy::Disabled {
                tools_enabled += 1;
                raw_bytes += tb;
                raw_tokens += tt;
            }
            let agg = mcp_tool_aggs
                .get(&(c.connector_id.clone(), exp.clone()))
                .or_else(|| mcp_tool_aggs.get(&(c.connector_id.clone(), t.name.clone())));
            let (calls, errors, denials, truncated, payload_tokens, p50) = match agg {
                Some(a) => {
                    srv_calls += a.calls;
                    srv_errors += a.errors;
                    srv_denials += a.denials;
                    srv_truncated += a.truncated;
                    srv_payload += a.payload_tokens;
                    srv_latencies.extend_from_slice(&a.latencies_ms);
                    (
                        a.calls,
                        a.errors,
                        a.denials,
                        a.truncated,
                        a.payload_tokens,
                        percentile(&a.latencies_ms, 50),
                    )
                }
                None => (0, 0, 0, 0, 0, None),
            };
            let avg_payload = if calls > 0 {
                payload_tokens / calls as u64
            } else {
                0
            };
            if payload_tokens > 0 {
                heaviest_tools.push(ToolPayloadRow {
                    name: exp.clone(),
                    connector_name: Some(c.name.clone()),
                    is_mcp: true,
                    calls,
                    payload_tokens,
                    avg_payload_tokens: avg_payload,
                    truncated,
                    errors,
                    p50_latency_ms: p50,
                });
            }
            tools_out.push(McpToolUsage {
                name: t.name.clone(),
                exposed_name: exp,
                kind: t.kind,
                policy: eff,
                raw_schema_bytes: tb,
                raw_schema_tokens: tt,
                calls,
                errors,
                denials,
                truncated,
                payload_tokens,
                avg_payload_tokens: avg_payload,
                p50_latency_ms: p50,
            });
        }
        tools_out.sort_by_key(|a| std::cmp::Reverse(a.raw_schema_tokens));

        let (eager_turns, effective_eager_tokens) = connector_eager_turns
            .get(&c.connector_id)
            .copied()
            .unwrap_or((0, 0));
        let claude_native_deferred = connector_claude_deferred.contains(&c.connector_id)
            || (c.delivery_mode != McpDeliveryMode::ForceLazy && policy.claude_tool_search_pct > 0);

        let per_harness: Vec<HarnessDeliveryStatus> = harnesses_for_status
            .iter()
            .map(|&agent| harness_delivery_status(c, agent, &policy, raw_tokens))
            .collect();

        // Alerts: HeavyEager & DeadWeight.
        if c.enabled && raw_tokens >= HEAVY_EAGER_ALERT_TOKENS && eager_turns > 0 {
            mcp_alerts.push(McpAlert {
                connector_id: c.connector_id.clone(),
                name: c.name.clone(),
                kind: McpAlertKind::HeavyEager,
                raw_schema_tokens: raw_tokens,
                raw_schema_bytes: raw_bytes,
                eager_turns,
                eager_tokens: effective_eager_tokens,
                calls: srv_calls,
                summary: format!(
                    "{} exposes {} tools (~{} tokens). Sent eagerly across {} non-deferred turns ({} calls).",
                    c.name,
                    tools_enabled,
                    raw_tokens,
                    eager_turns,
                    srv_calls
                ),
            });
        } else if c.enabled && ws_count > 0 && raw_tokens >= DEAD_WEIGHT_ALERT_TOKENS && srv_calls == 0 {
            mcp_alerts.push(McpAlert {
                connector_id: c.connector_id.clone(),
                name: c.name.clone(),
                kind: McpAlertKind::DeadWeight,
                raw_schema_tokens: raw_tokens,
                raw_schema_bytes: raw_bytes,
                eager_turns,
                eager_tokens: effective_eager_tokens,
                calls: 0,
                summary: format!(
                    "{} is enabled in {} workspace{} (~{} raw schema tokens) with 0 calls in this period.",
                    c.name,
                    ws_count,
                    if ws_count == 1 { "" } else { "s" },
                    raw_tokens
                ),
            });
        }

        mcp_total_calls += srv_calls;
        mcp_errors += srv_errors;
        mcp_denials += srv_denials;
        mcp_truncated += srv_truncated;
        mcp_runtime_payload_tokens += srv_payload;
        all_mcp_latencies.extend_from_slice(&srv_latencies);

        mcp_servers.push(McpServerUsage {
            connector_id: c.connector_id.clone(),
            name: c.name.clone(),
            enabled: c.enabled,
            is_builtin: false,
            workspace_count: ws_count,
            tools_enabled,
            tools_total: c.tools.len() as u32,
            raw_schema_bytes: raw_bytes,
            raw_schema_tokens: raw_tokens,
            effective_eager_tokens,
            eager_turns,
            claude_native_deferred,
            runtime_payload_tokens: srv_payload,
            calls: srv_calls,
            errors: srv_errors,
            denials: srv_denials,
            truncated: srv_truncated,
            p50_latency_ms: percentile(&srv_latencies, 50),
            p95_latency_ms: percentile(&srv_latencies, 95),
            delivery_mode: c.delivery_mode,
            per_harness,
            tools: tools_out,
        });
    }

    // Add AgentOS built-ins row.
    {
        let mut bi_calls = 0u32;
        let mut bi_errors = 0u32;
        let mut bi_denials = 0u32;
        let mut bi_trunc = 0u32;
        let mut bi_payload = 0u64;
        let mut bi_latencies: Vec<i64> = Vec::new();
        let mut bi_tools: Vec<McpToolUsage> = Vec::new();
        for (name, b, t) in &builtin_tool_sizes {
            let agg = mcp_tool_aggs.get(&(BUILTIN_CONNECTOR_ID.to_string(), name.clone()));
            let (calls, errors, denials, truncated, payload_tokens, p50) = match agg {
                Some(a) => {
                    bi_calls += a.calls;
                    bi_errors += a.errors;
                    bi_denials += a.denials;
                    bi_trunc += a.truncated;
                    bi_payload += a.payload_tokens;
                    bi_latencies.extend_from_slice(&a.latencies_ms);
                    (
                        a.calls,
                        a.errors,
                        a.denials,
                        a.truncated,
                        a.payload_tokens,
                        percentile(&a.latencies_ms, 50),
                    )
                }
                None => (0, 0, 0, 0, 0, None),
            };
            let avg_payload = if calls > 0 {
                payload_tokens / calls as u64
            } else {
                0
            };
            if payload_tokens > 0 {
                heaviest_tools.push(ToolPayloadRow {
                    name: name.clone(),
                    connector_name: Some("AgentOS Built-ins".to_string()),
                    is_mcp: true,
                    calls,
                    payload_tokens,
                    avg_payload_tokens: avg_payload,
                    truncated,
                    errors,
                    p50_latency_ms: p50,
                });
            }
            bi_tools.push(McpToolUsage {
                name: name.clone(),
                exposed_name: name.clone(),
                kind: ToolKind::Read,
                policy: ToolPolicy::Auto,
                raw_schema_bytes: *b,
                raw_schema_tokens: *t,
                calls,
                errors,
                denials,
                truncated,
                payload_tokens,
                avg_payload_tokens: avg_payload,
                p50_latency_ms: p50,
            });
        }
        mcp_total_calls += bi_calls;
        mcp_errors += bi_errors;
        mcp_denials += bi_denials;
        mcp_truncated += bi_trunc;
        mcp_runtime_payload_tokens += bi_payload;
        all_mcp_latencies.extend_from_slice(&bi_latencies);

        mcp_servers.push(McpServerUsage {
            connector_id: BUILTIN_CONNECTOR_ID.to_string(),
            name: "AgentOS Built-ins".to_string(),
            enabled: true,
            is_builtin: true,
            workspace_count: workspaces.len() as u32,
            tools_enabled: builtins_count,
            tools_total: builtins_count,
            raw_schema_bytes: builtins_bytes,
            raw_schema_tokens: builtins_tokens,
            effective_eager_tokens: builtins_tokens.saturating_mul(total_turns as u64),
            eager_turns: total_turns,
            claude_native_deferred: false,
            runtime_payload_tokens: bi_payload,
            calls: bi_calls,
            errors: bi_errors,
            denials: bi_denials,
            truncated: bi_trunc,
            p50_latency_ms: percentile(&bi_latencies, 50),
            p95_latency_ms: percentile(&bi_latencies, 95),
            delivery_mode: McpDeliveryMode::AlwaysEager,
            per_harness: vec![],
            tools: bi_tools,
        });
    }
    mcp_servers.sort_by(|a, b| {
        b.effective_eager_tokens
            .cmp(&a.effective_eager_tokens)
            .then_with(|| b.raw_schema_tokens.cmp(&a.raw_schema_tokens))
    });

    // Sandbox tools aggregation.
    let mut sandbox_runtime_payload_tokens = 0u64;
    let mut sandbox_tools: Vec<ToolPayloadRow> = sandbox_tool_aggs
        .into_iter()
        .map(|(name, agg)| {
            sandbox_runtime_payload_tokens += agg.payload_tokens;
            let avg = if agg.calls > 0 {
                agg.payload_tokens / agg.calls as u64
            } else {
                0
            };
            let row = ToolPayloadRow {
                name,
                connector_name: None,
                is_mcp: false,
                calls: agg.calls,
                payload_tokens: agg.payload_tokens,
                avg_payload_tokens: avg,
                truncated: agg.truncated,
                errors: agg.errors,
                p50_latency_ms: percentile(&agg.latencies_ms, 50),
            };
            if row.payload_tokens > 0 {
                heaviest_tools.push(row.clone());
            }
            row
        })
        .collect();
    sandbox_tools.sort_by_key(|a| std::cmp::Reverse(a.payload_tokens));
    heaviest_tools.sort_by_key(|a| std::cmp::Reverse(a.payload_tokens));
    heaviest_tools.truncate(15);

    // Skills & Workspaces context budget.
    let mut skills_out: Vec<SkillUsageRow> = Vec::new();
    let approved_skills: Vec<&Skill> = skill_list
        .skills
        .iter()
        .filter(|sk| sk.state == SkillState::Approved)
        .collect();

    for sk in &approved_skills {
        let catalog_text = format!("{}: {}", sk.name, sk.description);
        let catalog_tokens = tokenizer::count_tokens(&catalog_text);
        let body_tokens = read_skill_md_tokens(Path::new(&sk.path));
        let norm_name = sk.name.to_ascii_lowercase();
        let invocations = skill_invocations.get(&norm_name).copied().unwrap_or(0);
        let scope = if sk.everywhere {
            "All workspaces".to_string()
        } else {
            let n = workspaces
                .iter()
                .filter(|w| w.skills.enabled.contains(&sk.skill_id))
                .count();
            if n == 1 {
                workspaces
                    .iter()
                    .find(|w| w.skills.enabled.contains(&sk.skill_id))
                    .map(|w| w.name.clone())
                    .unwrap_or_else(|| "1 workspace".to_string())
            } else {
                format!("{n} workspaces")
            }
        };
        let active_turns: u32 = workspaces
            .iter()
            .filter(|w| sk.everywhere || w.skills.enabled.contains(&sk.skill_id))
            .map(|w| ws_turns.get(&w.workspace_id).copied().unwrap_or(0))
            .sum();
        skills_out.push(SkillUsageRow {
            skill_id: sk.skill_id.clone(),
            name: sk.name.clone(),
            scope,
            is_project: false,
            catalog_tokens,
            body_tokens,
            file_count: sk.files,
            total_bytes: sk.bytes,
            invocations,
            loaded_tokens: body_tokens.saturating_mul(invocations as u64),
            catalog_x_turns: catalog_tokens.saturating_mul(active_turns as u64),
        });
    }

    let mut workspaces_out: Vec<WorkspaceContextBudget> = Vec::new();
    for w in &workspaces {
        if p.workspace_id
            .as_deref()
            .is_some_and(|wid| w.workspace_id != wid)
        {
            continue;
        }
        let ws_mcp_raw: u64 = connector_rows
            .iter()
            .filter(|c| c.enabled && w.connectors.contains(&c.connector_id))
            .map(|c| connector_raw_schema_tokens(c, connector_policies.get(&c.connector_id)))
            .sum();

        let mut ws_skills_catalog: u64 = approved_skills
            .iter()
            .filter(|sk| sk.everywhere || w.skills.enabled.contains(&sk.skill_id))
            .map(|sk| tokenizer::count_tokens(&format!("{}: {}", sk.name, sk.description)))
            .sum();

        // Include workspace-local project skills.
        if let Ok(ws_skill_list) = crate::skills::list_for(ctx, Some(&w.workspace_id)) {
            let wt = ws_turns.get(&w.workspace_id).copied().unwrap_or(0);
            for psk in ws_skill_list.project {
                let cat_tok =
                    tokenizer::count_tokens(&format!("{}: {}", psk.name, psk.description));
                ws_skills_catalog += cat_tok;
                let full_path = Path::new(&w.path).join(&psk.path);
                let body_tok = read_skill_md_tokens(&full_path);
                let (files, bytes) = dir_file_stats(&full_path, 200);
                let inv = skill_invocations
                    .get(&psk.name.to_ascii_lowercase())
                    .copied()
                    .unwrap_or(0);
                skills_out.push(SkillUsageRow {
                    skill_id: format!("project:{}:{}", w.workspace_id, psk.name),
                    name: psk.name,
                    scope: format!("{} (project)", w.name),
                    is_project: true,
                    catalog_tokens: cat_tok,
                    body_tokens: body_tok,
                    file_count: files,
                    total_bytes: bytes,
                    invocations: inv,
                    loaded_tokens: body_tok.saturating_mul(inv as u64),
                    catalog_x_turns: cat_tok.saturating_mul(wt as u64),
                });
            }
        }

        let (memory_tokens, memory_topics) = if w.memory.enabled {
            match crate::memories::session_block(ctx, &w.workspace_id) {
                Some((block, used)) => (tokenizer::count_tokens(&block), used.topics as u32),
                None => (0, 0),
            }
        } else {
            (0, 0)
        };
        let (memory_reads, memory_read_tokens) = ws_memory_reads
            .get(&w.workspace_id)
            .copied()
            .unwrap_or((0, 0));

        let (repo_file, repo_bytes, repo_tokens) = scan_repo_instruction_file(Path::new(&w.path));

        workspaces_out.push(WorkspaceContextBudget {
            workspace_id: w.workspace_id.clone(),
            name: if w.kind == WorkspaceKind::Scratch {
                "Quick tasks".to_string()
            } else {
                w.name.clone()
            },
            scratch: w.kind == WorkspaceKind::Scratch,
            sessions: ws_session_counts.get(&w.workspace_id).copied().unwrap_or(0),
            mcp_raw_tokens: ws_mcp_raw,
            builtins_tokens,
            skills_catalog_tokens: ws_skills_catalog,
            memory_tokens,
            memory_topics,
            memory_reads,
            memory_read_tokens,
            repo_instruction_file: repo_file,
            repo_instruction_bytes: repo_bytes,
            repo_instruction_tokens: repo_tokens,
        });
    }
    workspaces_out.sort_by_key(|a| std::cmp::Reverse(a.total_tokens()));
    skills_out.sort_by(|a, b| {
        b.loaded_tokens
            .cmp(&a.loaded_tokens)
            .then_with(|| b.catalog_tokens.cmp(&a.catalog_tokens))
    });

    // Startup context summary across workspaces (weighted or simple average of active workspaces).
    let startup_summary = compute_startup_summary(
        &workspaces_out,
        &connector_rows,
        &connector_policies,
        &workspaces,
        &policy,
        builtins_tokens,
        builtins_count,
    );

    let warm_cache_hit_pct =
        (warm_input > 0).then(|| (warm_cache_read as f64 * 100.0 / warm_input as f64).round() as u32);
    let cold_cache_hit_pct =
        (cold_input > 0).then(|| (cold_cache_read as f64 * 100.0 / cold_input as f64).round() as u32);

    let prior_total_tokens = since.and_then(|_| {
        let t = prior_tokens.total();
        (t > 0).then_some(t)
    });
    let prior_cache_hit_pct = since.and_then(|_| prior_tokens.cache_hit_pct());

    let mut billed_sources: Vec<String> = billed_sources_set.into_iter().collect();
    billed_sources.sort();

    let wasted_tokens = rewound_tokens_total
        .saturating_add(cancelled_error_tokens)
        .saturating_add(background_tokens);

    Ok(UsageReport {
        since,
        until: now,
        sessions: active_sessions,
        interactive_sessions,
        automation_sessions,
        turns: total_turns,
        prior_total_tokens,
        prior_cache_hit_pct,
        tokens: total_tokens,
        warm_cache_hit_pct,
        cold_cache_hit_pct,
        cache_busts: total_cache_busts,
        billed_usd,
        billed_cache_saved_usd,
        billed_sources,
        sub_equiv_usd,
        sub_cache_saved_usd,
        interactive_equiv_usd,
        automation_equiv_usd,
        wasted_tokens,
        rewound_tokens: rewound_tokens_total,
        rewound_count: rewound_count_total,
        cancelled_error_tokens,
        background_tokens,
        daily,
        startup_summary,
        models,
        mcp_servers,
        sandbox_tools,
        heaviest_tools,
        mcp_alerts,
        mcp_total_calls,
        mcp_ok_calls: mcp_total_calls.saturating_sub(mcp_errors + mcp_denials),
        mcp_errors,
        mcp_denials,
        mcp_truncated,
        mcp_p50_latency_ms: percentile(&all_mcp_latencies, 50),
        mcp_p95_latency_ms: percentile(&all_mcp_latencies, 95),
        mcp_runtime_payload_tokens,
        sandbox_runtime_payload_tokens,
        deferral_policy: policy,
        workspaces: workspaces_out,
        skills: skills_out,
        sessions_list,
    })
}

/// Deep forensics for a single session (`usage.session`).
pub fn session_detail(
    ctx: &Ctx,
    builtin_defs: &[Value],
    p: &UsageSessionParams,
) -> Result<SessionUsageDetail, RpcError> {
    let internal = |e: anyhow::Error| RpcError::internal(e.to_string());
    let s = ctx
        .store
        .session_get(&p.session_id)
        .map_err(internal)?
        .ok_or_else(|| RpcError::invalid_params(format!("no session {}", p.session_id)))?;
    let ws = ctx
        .store
        .workspace_get(&s.workspace_id)
        .map_err(internal)?;
    let profiles = ctx.store.profile_list().map_err(internal)?;
    let profile = s
        .profile_id
        .as_deref()
        .and_then(|id| profiles.iter().find(|pr| pr.profile_id == id));
    let connector_rows = ctx.store.connector_list().map_err(internal)?;
    let events = ctx
        .store
        .session_usage_events(&s.session_id)
        .map_err(internal)?;
    let gws = ctx
        .store
        .gateway_requests_for_session(&s.session_id)
        .map_err(internal)?;
    let checkpoints_count = ctx
        .store
        .session_checkpoint_count(&s.session_id)
        .unwrap_or(0);
    let policy = deferral_policy(&ctx.store);

    let native_data = load_native_for_session(ctx, &s, profile);
    let event_refs: Vec<&Event> = events.iter().collect();
    let rewound_seqs = compute_rewound_seqs(&event_refs);

    let mut slug_to_connector: HashMap<String, &ConnectorRow> = HashMap::new();
    for c in &connector_rows {
        slug_to_connector.insert(slug(&c.name), c);
    }

    let mut turns: Vec<TurnUsagePoint> = Vec::new();
    let mut turn_started: HashMap<i64, i64> = HashMap::new();
    let mut approval_asked: HashMap<String, i64> = HashMap::new();
    let mut approval_waits: Vec<i64> = Vec::new();
    struct CallMeta {
        ts: i64,
        raw_name: String,
        conn_name: Option<String>,
        is_mcp: bool,
    }
    #[derive(Default)]
    struct PayloadAcc {
        calls: u32,
        tokens: u64,
        truncated: u32,
        errors: u32,
        latencies: Vec<i64>,
    }
    let mut tool_calls_by_id: HashMap<String, CallMeta> = HashMap::new();
    let mut tool_latencies: Vec<i64> = Vec::new();
    let mut tool_payload_map: HashMap<(String, Option<String>, bool), PayloadAcc> = HashMap::new();
    let mut subagent_map: HashMap<String, SubagentUsageRow> = HashMap::new();
    let mut subagent_start_ts: HashMap<String, i64> = HashMap::new();

    let mut internals = SessionInternals {
        allowed_hosts_count: ws
            .as_ref()
            .map(|w| w.network.custom_hosts.len() as u32)
            .unwrap_or(0),
        is_fork: s.forked_from.is_some(),
        checkpoints_count,
        events_count: events.len() as u32,
        ..Default::default()
    };

    let mut active_ms = 0i64;
    let mut wait_ms = 0i64;
    let mut rewound_tokens = 0u64;
    let mut rewound_count = 0u32;
    let mut cache_busts = 0u32;
    let mut side_questions_count = 0u32;
    let mut side_and_title_tokens = 0u64;
    let mut acp_tokens = TokenBreakdown::default();
    let mut model_id = session_config_model(&s);
    let mut effort = session_config_effort(&s);
    let mut acp_cost_usd: Option<f64> = None;
    let mut prev_ctx = 0u64;
    let mut peak_ctx = 0u64;

    for ev in &events {
        match ev.kind {
            EventType::SessionState => {
                if let Some(pseq) = ev.payload["prompt_seq"].as_i64() {
                    turn_started.insert(pseq, ev.ts);
                }
            }
            EventType::Prompt => {
                if ev.payload["tracked"].as_bool() == Some(true) {
                    internals.prompts_queued += 1;
                }
            }
            EventType::PromptDropped => {
                internals.prompts_dropped += 1;
            }
            EventType::SessionRewound => {
                rewound_count += 1;
            }
            EventType::NetDenied => {
                internals.net_denied += 1;
            }
            EventType::ApprovalRequested => {
                if let Some(aid) = ev.payload["approval_id"].as_str() {
                    approval_asked.insert(aid.to_string(), ev.ts);
                }
            }
            EventType::ApprovalResolved => {
                if let Some(aid) = ev.payload["approval_id"].as_str() {
                    if let Some(start) = approval_asked.remove(aid) {
                        let w = (ev.ts - start).max(0);
                        wait_ms += w;
                        approval_waits.push(w);
                    }
                }
            }
            EventType::SideQuestion => {
                side_questions_count += 1;
            }
            EventType::SideEnd => {
                let tb = parse_usage_breakdown(&ev.payload["usage"]);
                side_and_title_tokens += tb.total();
            }
            EventType::SubagentMessage => {
                if let Some(pid) = ev.payload["parent_tool_call_id"].as_str() {
                    if let Some(row) = subagent_map.get_mut(pid) {
                        if let Some(text) = ev.payload["text"].as_str() {
                            row.report_tokens += tokenizer::count_tokens(text);
                        }
                    }
                }
            }
            EventType::ToolCall => {
                internals.tools_total += 1;
                let cid = ev.payload["tool_call_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let raw_name = ev.payload["tool_name"]
                    .as_str()
                    .or_else(|| ev.payload["name"].as_str())
                    .unwrap_or("tool")
                    .to_string();
                let is_mcp =
                    ev.payload["source"].as_str() == Some("mcp") || raw_name.contains("__");
                let conn_name = if is_mcp {
                    resolve_connector_name(&raw_name, &slug_to_connector)
                } else {
                    None
                };
                let parent_id = ev.payload["parent_tool_call_id"]
                    .as_str()
                    .map(str::to_string);
                if let Some(ref pid) = parent_id {
                    if let Some(sub) = subagent_map.get_mut(pid) {
                        sub.tool_calls += 1;
                    }
                }
                if let Some(sub) = ev.payload.get("subagent").filter(|v| v.is_object()) {
                    let desc = sub["description"]
                        .as_str()
                        .unwrap_or(&raw_name)
                        .to_string();
                    let atype = sub["agent_type"]
                        .as_str()
                        .unwrap_or("subagent")
                        .to_string();
                    subagent_start_ts.insert(cid.clone(), ev.ts);
                    subagent_map.insert(
                        cid.clone(),
                        SubagentUsageRow {
                            call_id: cid.clone(),
                            description: desc,
                            agent_type: atype,
                            model_id: None,
                            tool_calls: 0,
                            duration_ms: 0,
                            tokens: 0,
                            report_tokens: 0,
                        },
                    );
                }
                if !cid.is_empty() {
                    tool_calls_by_id.insert(
                        cid,
                        CallMeta {
                            ts: ev.ts,
                            raw_name,
                            conn_name,
                            is_mcp,
                        },
                    );
                }
            }
            EventType::ToolResult => {
                let cid = ev.payload["tool_call_id"].as_str().unwrap_or_default();
                let status = ev.payload["status"].as_str().unwrap_or("ok");
                let is_err = status == "failed" || status == "error";
                let is_denied = status == "denied";
                let is_sandbox_denied = ev.payload["sandbox_denied"].as_bool() == Some(true);
                let is_trunc = ev.payload["truncated"].as_bool() == Some(true);
                if is_err {
                    internals.tools_failed += 1;
                } else if is_denied {
                    internals.tools_denied += 1;
                } else {
                    internals.tools_ok += 1;
                }
                if is_sandbox_denied {
                    internals.sandbox_denials += 1;
                }
                if is_trunc {
                    internals.tools_truncated += 1;
                }
                let payload_toks = estimate_tool_result_tokens(&ev.payload);

                if let Some(sub) = subagent_map.get_mut(cid) {
                    sub.report_tokens += payload_toks;
                    if let Some(start) = subagent_start_ts.get(cid) {
                        sub.duration_ms = (ev.ts - *start).max(0);
                    }
                }

                if let Some(meta) = tool_calls_by_id.get(cid) {
                    let lat = (ev.ts - meta.ts).max(0);
                    tool_latencies.push(lat);
                    let display_name = if meta.is_mcp {
                        meta.raw_name.clone()
                    } else {
                        normalize_sandbox_tool_name(&meta.raw_name)
                    };
                    let entry = tool_payload_map
                        .entry((display_name, meta.conn_name.clone(), meta.is_mcp))
                        .or_default();
                    entry.calls += 1;
                    entry.tokens += payload_toks;
                    if is_trunc {
                        entry.truncated += 1;
                    }
                    if is_err {
                        entry.errors += 1;
                    }
                    entry.latencies.push(lat);
                }
            }
            EventType::TurnEnd => {
                let pseq = ev.payload["prompt_seq"].as_i64().unwrap_or(0);
                let dur = turn_started
                    .remove(&pseq)
                    .map(|start| (ev.ts - start).max(0))
                    .unwrap_or(0);
                active_ms += dur;
                let turn_model = ev.payload["model"]
                    .as_str()
                    .filter(|m| !m.is_empty())
                    .map(str::to_string);
                if turn_model.is_some() {
                    model_id = turn_model.clone();
                }
                if let Some(ef) = ev.payload["effort"].as_str().filter(|e| !e.is_empty()) {
                    effort = Some(ef.to_string());
                }
                if let Some(c) = ev.payload["cost_usd"].as_f64() {
                    *acp_cost_usd.get_or_insert(0.0) += c;
                }
                let tb = parse_usage_breakdown(&ev.payload["usage"]);
                let stop = ev.payload["stop_reason"]
                    .as_str()
                    .unwrap_or("end_turn")
                    .to_string();
                if rewound_seqs.contains(&ev.seq) {
                    rewound_tokens += tb.total();
                }
                let turn_idx = (turns.len() + 1) as u32;
                let ctx_toks = ev.payload["context_used"]
                    .as_u64()
                    .unwrap_or_else(|| tb.total_input());
                let cache_bust = turn_idx > 1 && prev_ctx > 4_000 && tb.cache_read == 0 && tb.total_input() > 0;
                if cache_bust {
                    cache_busts += 1;
                }
                let compaction_drop = if prev_ctx > 20_000 && ctx_toks > 0 && ctx_toks * 100 < prev_ctx * 65 {
                    prev_ctx.saturating_sub(ctx_toks)
                } else {
                    0
                };
                if ctx_toks > 0 {
                    peak_ctx = peak_ctx.max(ctx_toks);
                    prev_ctx = ctx_toks;
                }
                acp_tokens.add(&tb);
                turns.push(TurnUsagePoint {
                    turn_index: turn_idx,
                    prompt_seq: pseq,
                    ts: ev.ts,
                    duration_ms: dur,
                    context_tokens: ctx_toks,
                    tokens: tb,
                    model_id: turn_model.or_else(|| model_id.clone()),
                    stop_reason: stop,
                    cache_bust,
                    compaction_drop_tokens: compaction_drop,
                });
            }
            _ => {}
        }
    }

    // Attach native subagent token attribution when available.
    let mut subagents: Vec<SubagentUsageRow> = subagent_map.into_values().collect();
    if let Some(ref nd) = native_data {
        let mut native_subs: Vec<(&String, &(Option<String>, u64))> =
            nd.subagent_by_id.iter().collect();
        native_subs.sort_by_key(|a| std::cmp::Reverse(a.1 .1));
        for (i, (_, (m, toks))) in native_subs.into_iter().enumerate() {
            if let Some(row) = subagents.get_mut(i) {
                row.model_id = m.clone();
                row.tokens = *toks;
            } else {
                subagents.push(SubagentUsageRow {
                    call_id: format!("native_sub_{i}"),
                    description: format!("Subagent {}", i + 1),
                    agent_type: "subagent".to_string(),
                    model_id: m.clone(),
                    tool_calls: 0,
                    duration_ms: 0,
                    tokens: *toks,
                    report_tokens: 0,
                });
            }
        }
        // Enrich turn context points from native compaction drops / peak context if host lacked them.
        peak_ctx = peak_ctx.max(nd.peak_context_tokens);
    }
    subagents.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| b.report_tokens.cmp(&a.report_tokens)));

    let has_exact_gw_cost = gws.iter().any(|g| g.cost_exact && g.cost_usd.is_some());
    let has_gw = !gws.is_empty();
    let source = if s.agent == AgentKind::Claude && native_data.is_some() {
        TelemetrySource::ClaudeJsonl
    } else if s.agent == AgentKind::Codex && native_data.is_some() {
        TelemetrySource::CodexRollout
    } else if has_gw {
        TelemetrySource::GatewaySse
    } else {
        TelemetrySource::Acp
    };
    let billing = if has_exact_gw_cost {
        BillingKind::ApiExact
    } else if has_gw || s.agent == AgentKind::Opencode {
        BillingKind::ApiCalc
    } else {
        BillingKind::SubEquiv
    };

    let (tokens, primary_model, api_calls, compactions, ctx_window) = if let Some(ref nd) = native_data {
        let tb = if !nd.total_tokens.is_empty() {
            nd.total_tokens.clone()
        } else {
            acp_tokens.clone()
        };
        (
            tb,
            nd.primary_model.clone().or(model_id),
            nd.api_calls.len() as u32,
            nd.compactions,
            nd.context_window_size,
        )
    } else if has_gw {
        let mut gw_tb = TokenBreakdown::default();
        let mut gw_m = model_id;
        for g in &gws {
            gw_tb.fresh_input += g.input_tokens;
            gw_tb.cache_read += g.cached_tokens;
            gw_tb.output += g.output_tokens;
            gw_tb.thought += g.reasoning_tokens;
            if gw_m.is_none() {
                gw_m = g.model.clone();
            }
        }
        let tb = if !gw_tb.is_empty() { gw_tb } else { acp_tokens.clone() };
        (tb, gw_m, gws.len() as u32, 0, None)
    } else {
        (acp_tokens.clone(), model_id, turns.len() as u32, 0, None)
    };

    let rate = pricing::pricing_for(primary_model.as_deref(), s.agent);
    let (calc_cost, _) = pricing::compute_cost_and_savings(&tokens, rate);
    let cost_usd = if has_exact_gw_cost {
        gws.iter().filter_map(|g| g.cost_usd).sum()
    } else if let Some(c) = acp_cost_usd.filter(|&c| c > 0.0) {
        c
    } else {
        calc_cost
    };

    // Gateway latency/throughput stats.
    let mut ttft_sum = 0u64;
    let mut ttft_n = 0u64;
    let mut tps_sum = 0.0f64;
    let mut tps_n = 0u64;
    for g in &gws {
        if let Some(t) = g.ttft_ms {
            ttft_sum += t.max(0) as u64;
            ttft_n += 1;
        }
        if g.duration_ms > 0 && g.output_tokens > 0 {
            let gen_ms = (g.duration_ms - g.ttft_ms.unwrap_or(0)).max(50) as f64;
            tps_sum += g.output_tokens as f64 / (gen_ms / 1000.0);
            tps_n += 1;
        }
    }

    // Compute startup baseline tokens for this session's workspace + harness.
    let builtins_tokens: u64 = builtin_defs
        .iter()
        .map(|v| tokenizer::tool_value_size(v).1)
        .sum();
    let startup_baseline_tokens = if let Some(ref w) = ws {
        let mut mcp_toks = 0u64;
        let claude_ts = native_data
            .as_ref()
            .and_then(|n| n.native_tool_search_active)
            .unwrap_or(s.agent == AgentKind::Claude && policy.claude_tool_search_pct > 0);
        for c in &connector_rows {
            if c.enabled && w.connectors.contains(&c.connector_id) {
                let pols = ctx.store.tool_policies(&c.connector_id).unwrap_or_default();
                let raw = connector_raw_schema_tokens(c, Some(&pols));
                if is_connector_eager_on_harness(c, s.agent, &policy, raw, claude_ts) {
                    mcp_toks += raw;
                }
            }
        }
        let mem_toks = if w.memory.enabled {
            crate::memories::session_block(ctx, &w.workspace_id)
                .map(|(b, _)| tokenizer::count_tokens(&b))
                .unwrap_or(0)
        } else {
            0
        };
        let (_, _, repo_toks) = scan_repo_instruction_file(Path::new(&w.path));
        builtins_tokens + mcp_toks + mem_toks + repo_toks
    } else {
        builtins_tokens
    };

    // Linux cgroup metrics (if active) + bounded worktree disk usage.
    if let Some(cg) = crate::cgroups::session_metrics(&s.session_id) {
        internals.cgroup_current_bytes = cg.current_bytes;
        internals.cgroup_peak_bytes = cg.peak_bytes;
        internals.cgroup_limit_bytes = cg.limit_bytes;
        internals.cgroup_oom_kills = cg.oom_kills;
        internals.cgroup_cpu_ms = cg.cpu_ms;
    }
    if let Some(ref wt) = s.worktree {
        let p = Path::new(&wt.path);
        if p.is_dir() {
            internals.worktree_bytes = Some(dir_file_stats(p, MAX_WORKTREE_SCAN_FILES).1);
        }
    }
    internals.p50_tool_ms = percentile(&tool_latencies, 50);
    internals.p95_tool_ms = percentile(&tool_latencies, 95);
    internals.avg_approval_wait_ms = (!approval_waits.is_empty())
        .then(|| approval_waits.iter().sum::<i64>() / approval_waits.len() as i64);

    let mut tool_payloads: Vec<ToolPayloadRow> = tool_payload_map
        .into_iter()
        .map(|((name, connector_name, is_mcp), acc)| ToolPayloadRow {
            name,
            connector_name,
            is_mcp,
            calls: acc.calls,
            payload_tokens: acc.tokens,
            avg_payload_tokens: if acc.calls > 0 {
                acc.tokens / acc.calls as u64
            } else {
                0
            },
            truncated: acc.truncated,
            errors: acc.errors,
            p50_latency_ms: percentile(&acc.latencies, 50),
        })
        .collect();
    tool_payloads.sort_by_key(|a| std::cmp::Reverse(a.payload_tokens));

    let ws_name = ws
        .as_ref()
        .map(|w| {
            if w.kind == WorkspaceKind::Scratch {
                "Quick tasks".to_string()
            } else {
                w.name.clone()
            }
        })
        .unwrap_or_else(|| s.workspace_id.clone());

    let summary = SessionUsageSummary {
        session_id: s.session_id.clone(),
        workspace_id: s.workspace_id.clone(),
        workspace_name: ws_name,
        title: s.title.clone().unwrap_or_else(|| s.session_id.clone()),
        agent: s.agent,
        model_id: Some(
            primary_model
                .clone()
                .unwrap_or_else(|| default_model_label(s.agent).to_string()),
        ),
        profile_name: profile.map(|pr| pr.name.clone()),
        state: s.state,
        created_at: s.created_at,
        active_ms,
        wait_ms,
        turns: turns.len() as u32,
        tokens,
        cost_usd,
        billing,
        source,
        is_automation: s.automation_id.is_some(),
        subagent_count: subagents.len() as u32,
        cache_busts,
        compactions,
        rewound_tokens,
        rewound_count,
        pr_number: s.pull_request.as_ref().map(|pr| pr.number),
    };

    Ok(SessionUsageDetail {
        summary,
        effort,
        api_calls,
        peak_context_tokens: peak_ctx,
        context_window_size: ctx_window.or(Some(rate.context_window)),
        avg_tok_per_sec: (tps_n > 0).then(|| tps_sum / tps_n as f64),
        avg_ttft_ms: (ttft_n > 0).then(|| ttft_sum / ttft_n),
        startup_baseline_tokens,
        turns,
        tool_payloads,
        subagents,
        side_questions_count,
        side_and_title_tokens,
        internals,
    })
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn compute_rewound_seqs(events: &[&Event]) -> HashSet<i64> {
    let mut masked = HashSet::new();
    for ev in events {
        if ev.kind == EventType::SessionRewound {
            let cutoff = ev.payload["cutoff_seq"].as_i64().unwrap_or(0);
            let replaced = ev.payload["replaced_prompt_seq"].as_i64().unwrap_or(0);
            for other in events {
                if (other.seq > cutoff && other.seq < ev.seq) || other.seq == replaced {
                    masked.insert(other.seq);
                }
            }
        }
    }
    masked
}

fn load_native_for_session(
    ctx: &Ctx,
    s: &Session,
    profile: Option<&AgentProfile>,
) -> Option<native::NativeSessionData> {
    let acp_id = s.acp_session_id.as_deref()?;
    match s.agent {
        AgentKind::Claude => {
            let dir = profile
                .map(|pr| PathBuf::from(&pr.config_dir))
                .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
                .unwrap_or_else(|| ctx.cfg.home_dir.join(".claude"));
            native::load_claude_session(&dir, acp_id)
        }
        AgentKind::Codex => {
            let dir = profile
                .map(|pr| PathBuf::from(&pr.config_dir))
                .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
                .unwrap_or_else(|| ctx.cfg.home_dir.join(".codex"));
            native::load_codex_session(&dir, acp_id)
        }
        _ => None,
    }
}

fn session_config_model(s: &Session) -> Option<String> {
    s.config_options
        .iter()
        .find(|o| o.category.as_deref() == Some("model") || o.id.eq_ignore_ascii_case("model"))
        .map(|o| o.current_value.clone())
        .filter(|v| !v.is_empty())
}

fn session_config_effort(s: &Session) -> Option<String> {
    s.config_options
        .iter()
        .find(|o| {
            o.category.as_deref() == Some("thought_level")
                || o.id.eq_ignore_ascii_case("effort")
                || o.id.eq_ignore_ascii_case("thought_level")
        })
        .map(|o| o.current_value.clone())
        .filter(|v| !v.is_empty())
}

fn default_model_label(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude (default)",
        AgentKind::Codex => "codex (default)",
        AgentKind::Antigravity => "gemini (default)",
        AgentKind::Opencode => "opencode (default)",
        AgentKind::Cursor => "cursor (default)",
        AgentKind::Fake => "fake-model",
    }
}

fn connector_raw_schema_tokens(
    c: &ConnectorRow,
    pols: Option<&Vec<(String, ToolPolicy)>>,
) -> u64 {
    let c_slug = slug(&c.name);
    let pols = pols.map(Vec::as_slice).unwrap_or(&[]);
    c.tools
        .iter()
        .filter(|t| c.effective_policy(t, pols).0 != ToolPolicy::Disabled)
        .map(|t| {
            let exp = exposed_name(&c_slug, &t.name);
            tokenizer::tool_schema_size(&exp, t.description.as_deref(), &t.definition).1
        })
        .sum()
}

fn is_connector_eager_on_harness(
    c: &ConnectorRow,
    agent: AgentKind,
    policy: &McpDeferralPolicy,
    raw_tokens: u64,
    claude_native_ts: bool,
) -> bool {
    match c.delivery_mode {
        McpDeliveryMode::ForceLazy => false,
        McpDeliveryMode::AlwaysEager => match agent {
            AgentKind::Antigravity => raw_tokens < 6_000,
            _ => true,
        },
        McpDeliveryMode::Auto => match agent {
            AgentKind::Claude => !claude_native_ts,
            AgentKind::Antigravity => raw_tokens < 6_000,
            AgentKind::Opencode | AgentKind::Codex | AgentKind::Cursor => {
                if !policy.defer_eager_harnesses {
                    true
                } else {
                    let over_tool = policy.eager_tool_threshold_tokens > 0
                        && raw_tokens > policy.eager_tool_threshold_tokens;
                    let over_budget = policy.eager_total_budget_tokens > 0
                        && raw_tokens > policy.eager_total_budget_tokens;
                    !(over_tool || over_budget)
                }
            }
            AgentKind::Fake => true,
        },
    }
}

fn harness_delivery_status(
    c: &ConnectorRow,
    agent: AgentKind,
    policy: &McpDeferralPolicy,
    raw_tokens: u64,
) -> HarnessDeliveryStatus {
    match c.delivery_mode {
        McpDeliveryMode::ForceLazy => HarnessDeliveryStatus {
            agent,
            status: "Gateway Lazy".to_string(),
            eager: false,
        },
        McpDeliveryMode::AlwaysEager => {
            if agent == AgentKind::Antigravity && raw_tokens >= 6_000 {
                HarnessDeliveryStatus {
                    agent,
                    status: "Gateway Capped (44 KB)".to_string(),
                    eager: false,
                }
            } else {
                HarnessDeliveryStatus {
                    agent,
                    status: if agent == AgentKind::Opencode {
                        "Eager (billed API)".to_string()
                    } else {
                        "Eager".to_string()
                    },
                    eager: true,
                }
            }
        }
        McpDeliveryMode::Auto => match agent {
            AgentKind::Claude => {
                if policy.claude_tool_search_pct > 0 {
                    HarnessDeliveryStatus {
                        agent,
                        status: "Native Tool Search".to_string(),
                        eager: false,
                    }
                } else {
                    HarnessDeliveryStatus {
                        agent,
                        status: "Native Default".to_string(),
                        eager: false,
                    }
                }
            }
            AgentKind::Antigravity => HarnessDeliveryStatus {
                agent,
                status: if raw_tokens >= 6_000 {
                    "Gateway Lazy (44 KB)".to_string()
                } else {
                    "Direct (<44 KB)".to_string()
                },
                eager: raw_tokens < 6_000,
            },
            AgentKind::Opencode | AgentKind::Codex | AgentKind::Cursor => {
                let eager = is_connector_eager_on_harness(c, agent, policy, raw_tokens, false);
                HarnessDeliveryStatus {
                    agent,
                    status: if !eager {
                        "Gateway Lazy".to_string()
                    } else if agent == AgentKind::Opencode {
                        "Eager (billed API)".to_string()
                    } else {
                        "Eager".to_string()
                    },
                    eager,
                }
            }
            AgentKind::Fake => HarnessDeliveryStatus {
                agent,
                status: "Eager".to_string(),
                eager: true,
            },
        },
    }
}

fn compute_startup_summary(
    ws_budgets: &[WorkspaceContextBudget],
    connectors: &[ConnectorRow],
    connector_policies: &HashMap<String, Vec<(String, ToolPolicy)>>,
    workspaces: &[Workspace],
    policy: &McpDeferralPolicy,
    builtins_tokens: u64,
    builtins_count: u32,
) -> StartupContextSummary {
    if ws_budgets.is_empty() {
        return StartupContextSummary {
            builtins_tokens,
            builtins_count,
            ..Default::default()
        };
    }
    let n = ws_budgets.len() as u64;
    let mcp_raw_tokens = ws_budgets.iter().map(|w| w.mcp_raw_tokens).sum::<u64>() / n;
    let skills_catalog_tokens =
        ws_budgets.iter().map(|w| w.skills_catalog_tokens).sum::<u64>() / n;
    let memory_tokens = ws_budgets.iter().map(|w| w.memory_tokens).sum::<u64>() / n;
    let repo_instructions_tokens = ws_budgets
        .iter()
        .map(|w| w.repo_instruction_tokens)
        .sum::<u64>()
        / n;

    let mut claude_mcp_sum = 0u64;
    let mut eager_mcp_sum = 0u64;
    for wb in ws_budgets {
        if let Some(w) = workspaces.iter().find(|w| w.workspace_id == wb.workspace_id) {
            for c in connectors {
                if !c.enabled || !w.connectors.contains(&c.connector_id) {
                    continue;
                }
                let raw = connector_raw_schema_tokens(c, connector_policies.get(&c.connector_id));
                if is_connector_eager_on_harness(
                    c,
                    AgentKind::Claude,
                    policy,
                    raw,
                    policy.claude_tool_search_pct > 0,
                ) {
                    claude_mcp_sum += raw;
                }
                if is_connector_eager_on_harness(c, AgentKind::Opencode, policy, raw, false) {
                    eager_mcp_sum += raw;
                }
            }
        }
    }
    let base = builtins_tokens + skills_catalog_tokens + memory_tokens + repo_instructions_tokens;
    StartupContextSummary {
        mcp_raw_tokens,
        claude_effective_tokens: base + claude_mcp_sum / n,
        eager_effective_tokens: base + eager_mcp_sum / n,
        builtins_tokens,
        builtins_count,
        skills_catalog_tokens,
        memory_tokens,
        repo_instructions_tokens,
    }
}

fn resolve_connector_id(
    exposed: &str,
    slug_map: &HashMap<String, &ConnectorRow>,
) -> Option<String> {
    let prefix = exposed.split("__").next()?;
    if prefix == "agenthost" {
        return Some(BUILTIN_CONNECTOR_ID.to_string());
    }
    slug_map.get(prefix).map(|c| c.connector_id.clone())
}

fn resolve_connector_name(
    exposed: &str,
    slug_map: &HashMap<String, &ConnectorRow>,
) -> Option<String> {
    let prefix = exposed.split("__").next()?;
    if prefix == "agenthost" {
        return Some("AgentOS Built-ins".to_string());
    }
    slug_map.get(prefix).map(|c| c.name.clone())
}

fn normalize_sandbox_tool_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Tool".to_string();
    }
    // Many ACP tool titles look like "Bash: cargo test" or "Read src/lib.rs".
    if let Some((head, _)) = trimmed.split_once(':') {
        let h = head.trim();
        if !h.is_empty() && h.len() <= 32 {
            return h.to_string();
        }
    }
    if let Some((head, _)) = trimmed.split_once(' ') {
        let h = head.trim();
        if !h.is_empty() && h.len() <= 24 {
            return h.to_string();
        }
    }
    trimmed.chars().take(32).collect()
}

fn estimate_tool_result_tokens(payload: &Value) -> u64 {
    if let Some(sent) = payload["sent_bytes"].as_u64() {
        if let Some(text) = payload["output"].as_str() {
            if !text.is_empty() && sent <= text.len() as u64 {
                return tokenizer::count_tokens(text);
            }
        }
        return (sent as f64 / 3.8).ceil() as u64;
    }
    if let Some(raw) = payload["raw_bytes"].as_u64() {
        if let Some(text) = payload["output"].as_str() {
            if !text.is_empty() && raw <= text.len() as u64 {
                return tokenizer::count_tokens(text);
            }
        }
        return (raw as f64 / 3.8).ceil() as u64;
    }
    if let Some(text) = payload["output"].as_str() {
        return tokenizer::count_tokens(text);
    }
    0
}

fn detect_prompt_skills(text: &str, counts: &mut HashMap<String, u32>) {
    for tok in text.split_whitespace() {
        let Some(rest) = tok.strip_prefix('/') else {
            continue;
        };
        let cleaned = rest
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != ':');
        if let Some(name) = cleaned
            .strip_prefix("skills:")
            .or_else(|| cleaned.strip_prefix("project:"))
        {
            if !name.is_empty() {
                *counts.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }
    }
}

fn detect_tool_call_skills(tool_name: &str, args: &Value, counts: &mut HashMap<String, u32>) {
    let lower = tool_name.to_ascii_lowercase();
    if lower == "skill" {
        if let Some(s) = args["skill"]
            .as_str()
            .or_else(|| args["name"].as_str())
        {
            let name = s.rsplit_once(':').map(|(_, n)| n).unwrap_or(s);
            if !name.is_empty() {
                *counts.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }
        return;
    }
    if lower.starts_with("read") {
        let path = args["file_path"]
            .as_str()
            .or_else(|| args["path"].as_str())
            .or_else(|| args["Path"].as_str())
            .unwrap_or_default();
        if path.ends_with("SKILL.md") {
            if let Some(parent) = Path::new(path).parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
                *counts.entry(parent.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }
    }
}

fn read_skill_md_tokens(dir: &Path) -> u64 {
    let path = dir.join("SKILL.md");
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    tokenizer::count_tokens(&text)
}

fn scan_repo_instruction_file(ws_path: &Path) -> (Option<String>, u64, u64) {
    const CANDIDATES: &[&str] = &[
        "CLAUDE.md",
        "AGENTS.md",
        ".cursorrules",
        "GEMINI.md",
        ".github/copilot-instructions.md",
    ];
    let mut names = Vec::new();
    let mut total_bytes = 0u64;
    let mut total_tokens = 0u64;
    for rel in CANDIDATES {
        let p = ws_path.join(rel);
        if let Ok(meta) = std::fs::metadata(&p) {
            if meta.is_file() && meta.len() <= 512 * 1024 {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    names.push((*rel).to_string());
                    total_bytes += meta.len();
                    total_tokens += tokenizer::count_tokens(&text);
                }
            }
        }
    }
    let label = (!names.is_empty()).then(|| names.join(" + "));
    (label, total_bytes, total_tokens)
}

fn dir_file_stats(root: &Path, max_files: usize) -> (u32, u64) {
    let mut files = 0u32;
    let mut bytes = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if files as usize >= max_files {
                return (files, bytes);
            }
            let name = entry.file_name();
            if name == ".git" || name == "node_modules" || name == "target" {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                files += 1;
                if let Ok(meta) = entry.metadata() {
                    bytes += meta.len();
                }
            }
        }
    }
    (files, bytes)
}

fn percentile(vals: &[i64], pct: usize) -> Option<i64> {
    if vals.is_empty() {
        return None;
    }
    let mut sorted = vals.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() - 1) * pct) / 100;
    Some(sorted[idx])
}

fn higher_fidelity_source(a: TelemetrySource, b: TelemetrySource) -> TelemetrySource {
    let rank = |s: TelemetrySource| match s {
        TelemetrySource::Acp => 0,
        TelemetrySource::GatewaySse => 1,
        TelemetrySource::CodexRollout => 2,
        TelemetrySource::ClaudeJsonl => 3,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn higher_precision_billing(a: BillingKind, b: BillingKind) -> BillingKind {
    let rank = |k: BillingKind| match k {
        BillingKind::SubEquiv => 0,
        BillingKind::ApiCalc => 1,
        BillingKind::ApiExact => 2,
    };
    if rank(b) > rank(a) { b } else { a }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
    }
}
