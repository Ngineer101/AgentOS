//! Gateway-side lazy overflow proxy for agents with eager MCP schema caps.
//!
//! Some ACP agents (currently Antigravity's `agy acp`) load all per-session
//! `mcpServers` tools eagerly with no lazy `call_mcp_tool` fallback, pack them
//! smallest-first into a ~56 KB budget, and silently drop everything larger.
//! When a workspace has several connectors or a single oversized tool (such as
//! PostHog's ~42 KB `exec` schema), those tools vanish completely.
//!
//! When a session's agent has a schema budget and the combined `tools/list`
//! payload exceeds it, the gateway keeps all AgentOS built-ins direct, packs
//! the smallest connector tools into the remaining budget, and exposes the
//! deferred connector tools through two small built-in meta-tools:
//!
//! - [`TOOL_SCHEMA_TOOL`] (`agenthost__tool_schema`): lists connector tools or
//!   returns the full, untrimmed description and `inputSchema` for one tool.
//! - [`CALL_TOOL_TOOL`] (`agenthost__call_tool`): invokes a deferred connector
//!   tool by its exposed `<connector>__<tool>` name, routing through the exact
//!   same policy, approval, rate-limit, and transcript path as direct calls.

use super::*;

pub const TOOL_SCHEMA_TOOL: &str = "agenthost__tool_schema";
pub const CALL_TOOL_TOOL: &str = "agenthost__call_tool";
/// Settings key storing [`McpDeferralPolicy`].
pub const DEFERRAL_POLICY_KEY: &str = "mcp_deferral_policy";

/// Safe eager tool-schema budget for Antigravity (`agy acp`), leaving ~11 KB
/// of headroom below its ~56 KB eviction threshold.
pub(super) const ANTIGRAVITY_TOOL_SCHEMA_BUDGET: usize = 44 * 1024;

/// Read the host's harness-aware MCP deferral policy (default when unset).
pub fn deferral_policy(store: &crate::store::Store) -> McpDeferralPolicy {
    store
        .setting_get::<McpDeferralPolicy>(DEFERRAL_POLICY_KEY)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Bytes reserved for [`TOOL_SCHEMA_TOOL`] + [`CALL_TOOL_TOOL`] when tools are
/// deferred. [`call_tool_def`] caps its inline catalog so the pair never
/// exceeds this reserve.
const MAX_META_TOOLS_BYTES: usize = 3 * 1024;

/// Maximum characters of inline deferred-tool catalog inside
/// `agenthost__call_tool`'s description so the meta-tool itself stays small
/// enough never to be evicted.
const MAX_CATALOG_CHARS: usize = 1600;

/// Maximum characters of a tool's 1-line summary in the inline catalog.
const SUMMARY_MAX_CHARS: usize = 80;

fn html_escape_extra(s: &str) -> usize {
    s.bytes()
        .filter(|b| matches!(b, b'<' | b'>' | b'&'))
        .count()
        * 5
}

/// Estimate the serialized declaration size of an MCP tool definition in bytes
/// (`name` + `description` + `inputSchema`, excluding `annotations`), including
/// the `\u003c`/`\u003e`/`\u0026` expansion that Go JSON encoders apply.
pub(super) fn tool_schema_bytes(def: &Value) -> usize {
    let mut size = 48; // JSON keys/braces overhead
    if let Some(name) = def["name"].as_str() {
        size += name.len();
    }
    if let Some(desc) = def["description"].as_str() {
        size += desc.len() + html_escape_extra(desc);
    }
    if let Some(schema) = def.get("inputSchema") {
        let s = schema.to_string();
        size += s.len() + html_escape_extra(&s);
    }
    size
}

/// Collapse whitespace and return a clean single-line summary of a tool
/// description, capped at `max_chars` Unicode scalar values.
fn one_line_summary(desc: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    let mut count = 0usize;
    let mut truncated = false;
    for ch in desc.chars() {
        let is_ws = ch.is_whitespace();
        if is_ws {
            if !prev_space {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(' ');
                count += 1;
                prev_space = true;
            }
        } else {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
            prev_space = false;
        }
    }
    let trimmed = out.trim_end();
    if truncated {
        format!("{trimmed}…")
    } else {
        trimmed.to_string()
    }
}

fn tool_schema_def() -> Value {
    json!({
        "name": TOOL_SCHEMA_TOOL,
        "description": "[AgentOS] Inspect the full description and input schema of a deferred connector tool before calling it with `agenthost__call_tool`. Omit `name` to list all enabled connector tools.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Full tool name (`<connector>__<tool>`), e.g. `posthog_personal__exec`. Omit to list all connector tools."
                }
            }
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "openWorldHint": false,
            "title": "Inspect connector tool schema"
        }
    })
}

fn call_tool_def(deferred: &[Value]) -> Value {
    let mut desc = String::from(
        "[AgentOS] Invoke a deferred connector tool by its full name (`<connector>__<tool>`). \
         Call `agenthost__tool_schema` first to inspect a tool's full description and input schema.\n\n\
         Deferred tools:\n",
    );
    let mut catalog = String::new();
    let mut catalog_encoded_bytes = 0usize;
    let total = deferred.len();
    let mut shown = 0usize;
    for (idx, def) in deferred.iter().enumerate() {
        let name = def["name"].as_str().unwrap_or_default();
        let summary = one_line_summary(def["description"].as_str().unwrap_or_default(), SUMMARY_MAX_CHARS);
        let line = if summary.is_empty() {
            format!("- {name}\n")
        } else {
            format!("- {name}: {summary}\n")
        };
        let line_encoded = line.len() + html_escape_extra(&line);
        let remaining_after = total - (idx + 1);
        let footer_reserve = if remaining_after > 0 { 96 } else { 0 };
        if shown > 0 && catalog_encoded_bytes + line_encoded + footer_reserve > MAX_CATALOG_CHARS {
            break;
        }
        catalog.push_str(&line);
        catalog_encoded_bytes += line_encoded;
        shown += 1;
    }
    desc.push_str(&catalog);
    if shown < total {
        let hidden = total - shown;
        desc.push_str(&format!(
            "… and {hidden} more (call `{TOOL_SCHEMA_TOOL}` with no arguments to list all)."
        ));
    } else if desc.ends_with('\n') {
        desc.pop();
    }

    json!({
        "name": CALL_TOOL_TOOL,
        "description": desc,
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Full connector tool name (`<connector>__<tool>`), e.g. `posthog_personal__exec`."
                },
                "arguments": {
                    "type": "object",
                    "description": "Arguments matching the tool's inputSchema (from `agenthost__tool_schema`)."
                }
            },
            "required": ["name"]
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": false,
            "openWorldHint": true,
            "title": "Call deferred connector tool"
        }
    })
}

/// Fit `builtins` + `connectors` within `budget` bytes.
///
/// Built-in tools are always returned directly. When `builtins` + `connectors`
/// already fits in `budget` (or there are no connector tools), everything is
/// returned untouched. Otherwise the smallest connector tools are packed into
/// the remaining budget and the rest are deferred behind [`TOOL_SCHEMA_TOOL`]
/// and [`CALL_TOOL_TOOL`].
pub(super) fn pack_tools_for_budget(
    builtins: Vec<Value>,
    connectors: Vec<Value>,
    budget: usize,
) -> Vec<Value> {
    if connectors.is_empty() {
        return builtins;
    }
    let builtins_bytes: usize = builtins.iter().map(tool_schema_bytes).sum();
    let connectors_bytes: usize = connectors.iter().map(tool_schema_bytes).sum();
    if builtins_bytes.saturating_add(connectors_bytes) <= budget {
        let mut out = builtins;
        out.extend(connectors);
        return out;
    }

    let remaining = budget.saturating_sub(builtins_bytes.saturating_add(MAX_META_TOOLS_BYTES));
    let mut ranked: Vec<(usize, usize)> = connectors
        .iter()
        .enumerate()
        .map(|(i, def)| (tool_schema_bytes(def), i))
        .collect();
    ranked.sort_unstable();

    let mut kept = vec![false; connectors.len()];
    let mut used = 0usize;
    for (sz, idx) in ranked {
        if used.saturating_add(sz) <= remaining {
            used += sz;
            kept[idx] = true;
        }
    }

    let mut direct = Vec::new();
    let mut deferred = Vec::new();
    for (idx, def) in connectors.into_iter().enumerate() {
        if kept[idx] {
            direct.push(def);
        } else {
            deferred.push(def);
        }
    }

    if deferred.is_empty() {
        let mut out = builtins;
        out.extend(direct);
        return out;
    }

    let mut out = builtins;
    out.push(tool_schema_def());
    out.push(call_tool_def(&deferred));
    out.extend(direct);
    out
}

/// Harness-aware tool packing across all agents:
///
/// - **Antigravity** (or explicit `budget_override`): always enforces a hard
///   byte ceiling so oversized tools are never silently evicted, deferring
///   `ForceLazy` tools first and packing the smallest remaining tools into the
///   budget.
/// - **Claude Code**: never double-defers `Auto` / `AlwaysEager` connectors
///   (Claude uses its native Tool Search); only defers connectors explicitly
///   marked [`McpDeliveryMode::ForceLazy`].
/// - **Eager harnesses (OpenCode, Codex, Cursor, Fake)**: defers `ForceLazy`
///   connectors; when `policy.defer_eager_harnesses` is on, also defers any
///   `Auto` tool above `policy.eager_tool_threshold_tokens` and packs remaining
///   `Auto` tools into `policy.eager_total_budget_tokens` while keeping
///   `AlwaysEager` tools direct.
pub(super) fn pack_tools_harness_aware(
    agent: Option<AgentKind>,
    builtins: Vec<Value>,
    connectors: Vec<(McpDeliveryMode, Value)>,
    policy: &McpDeferralPolicy,
    budget_override: Option<usize>,
) -> Vec<Value> {
    if connectors.is_empty() {
        return builtins;
    }

    // Hard byte budget path (Antigravity or explicit test/config override).
    let hard_budget = budget_override.or_else(|| {
        matches!(agent, Some(AgentKind::Antigravity)).then_some(ANTIGRAVITY_TOOL_SCHEMA_BUDGET)
    });
    if let Some(budget) = hard_budget {
        let mut forced_deferred = Vec::new();
        let mut eligible = Vec::new();
        for (mode, def) in connectors {
            if mode == McpDeliveryMode::ForceLazy {
                forced_deferred.push(def);
            } else {
                eligible.push(def);
            }
        }
        if forced_deferred.is_empty() {
            return pack_tools_for_budget(builtins, eligible, budget);
        }
        let builtins_bytes: usize = builtins.iter().map(tool_schema_bytes).sum();
        let remaining = budget.saturating_sub(builtins_bytes.saturating_add(MAX_META_TOOLS_BYTES));
        let mut ranked: Vec<(usize, usize)> = eligible
            .iter()
            .enumerate()
            .map(|(i, def)| (tool_schema_bytes(def), i))
            .collect();
        ranked.sort_unstable();
        let mut kept = vec![false; eligible.len()];
        let mut used = 0usize;
        for (sz, idx) in ranked {
            if used.saturating_add(sz) <= remaining {
                used += sz;
                kept[idx] = true;
            }
        }
        let mut direct = Vec::new();
        let mut deferred = forced_deferred;
        for (idx, def) in eligible.into_iter().enumerate() {
            if kept[idx] {
                direct.push(def);
            } else {
                deferred.push(def);
            }
        }
        let mut out = builtins;
        out.push(tool_schema_def());
        out.push(call_tool_def(&deferred));
        out.extend(direct);
        return out;
    }

    let is_claude = agent == Some(AgentKind::Claude);
    let mut direct = Vec::new();
    let mut auto_candidates: Vec<(u64, Value)> = Vec::new();
    let mut deferred = Vec::new();

    for (mode, def) in connectors {
        match mode {
            McpDeliveryMode::ForceLazy => deferred.push(def),
            McpDeliveryMode::AlwaysEager => direct.push(def),
            McpDeliveryMode::Auto => {
                if is_claude || !policy.defer_eager_harnesses {
                    direct.push(def);
                } else {
                    let (_, toks) = crate::usage::tokenizer::tool_value_size(&def);
                    if policy.eager_tool_threshold_tokens > 0 && toks > policy.eager_tool_threshold_tokens {
                        deferred.push(def);
                    } else {
                        auto_candidates.push((toks, def));
                    }
                }
            }
        }
    }

    if !auto_candidates.is_empty() {
        if policy.eager_total_budget_tokens > 0 {
            let mut order: Vec<(u64, usize)> = auto_candidates
                .iter()
                .enumerate()
                .map(|(i, (t, _))| (*t, i))
                .collect();
            order.sort_unstable();
            let mut keep = vec![false; auto_candidates.len()];
            let mut used = 0u64;
            for (toks, idx) in order {
                if used.saturating_add(toks) <= policy.eager_total_budget_tokens {
                    used = used.saturating_add(toks);
                    keep[idx] = true;
                }
            }
            for (idx, (_, def)) in auto_candidates.into_iter().enumerate() {
                if keep[idx] {
                    direct.push(def);
                } else {
                    deferred.push(def);
                }
            }
        } else {
            direct.extend(auto_candidates.into_iter().map(|(_, def)| def));
        }
    }

    if deferred.is_empty() {
        let mut out = builtins;
        out.extend(direct);
        return out;
    }

    let mut out = builtins;
    out.push(tool_schema_def());
    out.push(call_tool_def(&deferred));
    out.extend(direct);
    out
}

impl Gateway {
    /// Agent kind for `session_id`, if known.
    pub(super) fn session_agent(&self, session_id: &str) -> Option<AgentKind> {
        self.ctx
            .store
            .session_get(session_id)
            .ok()
            .flatten()
            .map(|s| s.agent)
    }

    /// Whether deferred meta-tools may be active for `session_id` (for `initialize` instructions).
    pub(super) fn may_defer_tools(&self, session_id: &str, workspace_id: &str) -> bool {
        if self.tool_schema_budget(session_id).is_some() {
            return true;
        }
        let policy = deferral_policy(&self.ctx.store);
        let agent = self.session_agent(session_id);
        if agent != Some(AgentKind::Claude) && policy.defer_eager_harnesses {
            return true;
        }
        self.list_tools(workspace_id)
            .iter()
            .any(|(c, _, _)| c.delivery_mode == McpDeliveryMode::ForceLazy)
    }

    /// Eager tool-schema budget for `session_id`, if its agent silently drops
    /// tools beyond a fixed cap.
    pub(super) fn tool_schema_budget(&self, session_id: &str) -> Option<usize> {
        if let Some(budget) = self.ctx.cfg.mcp_tool_budget_override {
            return Some(budget);
        }
        let agent = self.session_agent(session_id)?;
        match agent {
            AgentKind::Antigravity => Some(ANTIGRAVITY_TOOL_SCHEMA_BUDGET),
            _ => None,
        }
    }

    pub(super) fn tool_schema_tool(
        &self,
        session_id: &str,
        workspace_id: &str,
        args: Value,
    ) -> Value {
        let call_id = new_id("mcp");
        let _ = self.ctx.append(
            session_id,
            EventType::ToolCall,
            json!({
                "tool_call_id": call_id,
                "name": "tool_schema",
                "exposed_name": TOOL_SCHEMA_TOOL,
                "arguments": args,
                "source": "mcp",
                "connector_id": BUILTIN_CONNECTOR_ID,
                "connector_name": "AgentOS",
                "tool_kind": ToolKind::Read,
                "policy": ToolPolicy::Auto
            }),
        );
        let finish = |status: &str, output: &str| {
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                json!({
                    "tool_call_id": call_id,
                    "name": "tool_schema",
                    "status": status,
                    "output": output,
                    "source": "mcp",
                    "connector_id": BUILTIN_CONNECTOR_ID
                }),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached");
            return text_result(
                "AgentOS: too many MCP calls this minute; try again shortly",
                true,
            );
        }

        let tools = self.list_tools(workspace_id);
        let requested = args["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let Some(target) = requested else {
            if tools.is_empty() {
                finish("completed", "0 connector tools");
                return text_result("No connector tools are enabled for this workspace.", false);
            }
            let listing = tools
                .iter()
                .map(|(_, _, def)| {
                    let name = def["name"].as_str().unwrap_or_default();
                    let summary = one_line_summary(
                        def["description"].as_str().unwrap_or_default(),
                        120,
                    );
                    if summary.is_empty() {
                        format!("- {name}")
                    } else {
                        format!("- {name}: {summary}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            finish("completed", &format!("listed {} connector tools", tools.len()));
            return text_result(
                &format!(
                    "Enabled connector tools (call `{TOOL_SCHEMA_TOOL}` with `name` for full schema, then `{CALL_TOOL_TOOL}` to invoke):\n\n{listing}"
                ),
                false,
            );
        };

        let found = self.resolve_connector_tool(tools, target);
        let Some((_, _, def)) = found else {
            let msg = format!("unknown or disabled tool {target}");
            finish("failed", &msg);
            return text_result(&msg, true);
        };

        let payload = json!({
            "name": def["name"],
            "description": def["description"],
            "inputSchema": def["inputSchema"],
        });
        let mut out = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        let raw_len = out.len();
        if raw_len > RESULT_LIMIT {
            let (t, _) = truncate(&out, RESULT_LIMIT - 1024);
            out = format!("{t}\n[AgentOS: schema truncated from {raw_len} bytes]");
        }
        finish("completed", &format!("schema for {target} ({raw_len} bytes)"));
        text_result(&out, false)
    }

    pub(super) async fn call_deferred_tool(
        self: &Arc<Self>,
        session_id: &str,
        workspace_id: &str,
        args: Value,
    ) -> Value {
        let fail = |msg: &str| {
            let call_id = new_id("mcp");
            let _ = self.ctx.append(
                session_id,
                EventType::ToolCall,
                json!({
                    "tool_call_id": call_id,
                    "name": "call_tool",
                    "exposed_name": CALL_TOOL_TOOL,
                    "arguments": args,
                    "source": "mcp",
                    "connector_id": BUILTIN_CONNECTOR_ID,
                    "connector_name": "AgentOS",
                    "tool_kind": ToolKind::Write,
                    "policy": ToolPolicy::Auto
                }),
            );
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                json!({
                    "tool_call_id": call_id,
                    "name": "call_tool",
                    "status": "failed",
                    "output": msg,
                    "source": "mcp",
                    "connector_id": BUILTIN_CONNECTOR_ID
                }),
            );
            text_result(&format!("AgentOS: {msg}"), true)
        };

        let Some(target) = args["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return fail("give the `name` of the connector tool to call");
        };

        if target.starts_with("agenthost__") {
            return fail("built-in AgentOS tools should be called directly, not through agenthost__call_tool");
        }

        let target_args = match args.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(v) if v.is_object() => v.clone(),
            Some(_) => return fail("`arguments` must be a JSON object"),
        };

        self.call_connector_tool(session_id, workspace_id, target, target_args)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tool(name: &str, desc: &str, param_desc: &str) -> Value {
        json!({
            "name": name,
            "description": desc,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": param_desc}
                }
            },
            "annotations": {"readOnlyHint": true}
        })
    }

    #[test]
    fn under_budget_returns_all_tools_directly() {
        let builtins = vec![mk_tool("agenthost__git_fetch", "Fetch", "remote")];
        let connectors = vec![
            mk_tool("posthog__small", "Small tool", "x"),
            mk_tool("stripe__list", "List things", "y"),
        ];
        let out = pack_tools_for_budget(builtins, connectors, 44 * 1024);
        let names: Vec<&str> = out.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["agenthost__git_fetch", "posthog__small", "stripe__list"]);
    }

    #[test]
    fn oversized_tool_is_deferred_while_builtins_and_small_tools_stay_direct() {
        let builtins = vec![
            mk_tool("agenthost__git_fetch", "Fetch", "remote"),
            mk_tool("agenthost__create_automation", &"a".repeat(3000), "prompt"),
        ];
        let connectors = vec![
            mk_tool("posthog_personal__exec", "[PostHog] CLI exec", &"x".repeat(40_000)),
            mk_tool("nano__screenshot", "[nano] Take screenshot", "id"),
            mk_tool("cloudflare__whoami", "[CF] Whoami", ""),
        ];
        let out = pack_tools_for_budget(builtins, connectors, 12 * 1024);
        let names: Vec<&str> = out.iter().map(|t| t["name"].as_str().unwrap()).collect();

        // Built-ins always stay direct, even large ones.
        assert!(names.contains(&"agenthost__git_fetch"));
        assert!(names.contains(&"agenthost__create_automation"));
        // Small connector tools stay direct.
        assert!(names.contains(&"nano__screenshot"));
        assert!(names.contains(&"cloudflare__whoami"));
        // Oversized PostHog tool is deferred behind the two meta-tools.
        assert!(!names.contains(&"posthog_personal__exec"));
        assert!(names.contains(&TOOL_SCHEMA_TOOL));
        assert!(names.contains(&CALL_TOOL_TOOL));

        // Total serialized size fits cleanly inside budget.
        let total: usize = out.iter().map(tool_schema_bytes).sum();
        assert!(total <= 12 * 1024, "total={total} exceeded budget");

        // Deferred tool is advertised in call_tool's description.
        let call_def = out.iter().find(|t| t["name"] == CALL_TOOL_TOOL).unwrap();
        let desc = call_def["description"].as_str().unwrap();
        assert!(desc.contains("posthog_personal__exec"), "{desc}");
        assert!(desc.contains("[PostHog] CLI exec"), "{desc}");
    }

    #[test]
    fn many_deferred_tools_stay_bounded_inside_meta_tool_reserve() {
        let builtins = vec![mk_tool("agenthost__git_fetch", "Fetch", "remote")];
        let connectors: Vec<Value> = (0..80)
            .map(|i| {
                mk_tool(
                    &format!("big_connector__tool_{i:02}"),
                    &format!("[Big] Tool number {i} with a reasonably long description for testing"),
                    &"p".repeat(1500),
                )
            })
            .collect();
        let out = pack_tools_for_budget(builtins, connectors, 8 * 1024);
        let schema_def = out.iter().find(|t| t["name"] == TOOL_SCHEMA_TOOL).unwrap();
        let call_def = out.iter().find(|t| t["name"] == CALL_TOOL_TOOL).unwrap();

        let meta_bytes = tool_schema_bytes(schema_def) + tool_schema_bytes(call_def);
        assert!(
            meta_bytes <= MAX_META_TOOLS_BYTES,
            "meta_bytes={meta_bytes} exceeded reserve {MAX_META_TOOLS_BYTES}"
        );
        let desc = call_def["description"].as_str().unwrap();
        assert!(desc.contains("more (call `agenthost__tool_schema`"), "{desc}");

        let total: usize = out.iter().map(tool_schema_bytes).sum();
        assert!(total <= 8 * 1024, "total={total} exceeded budget");
    }

    #[test]
    fn html_escaping_is_accounted_for_in_size_estimate() {
        let plain = mk_tool("a__b", "hello", "world");
        let angle = mk_tool("a__b", "<example>&</example>", "<tag>");
        assert!(tool_schema_bytes(&angle) > tool_schema_bytes(&plain) + 25);
    }

    #[test]
    fn realistic_multi_connector_workspace_fits_under_antigravity_budget() {
        // 23 builtins (~18 KB) + 42 KB PostHog + 40 other connector tools (~75 KB).
        let builtins: Vec<Value> = (0..22)
            .map(|i| mk_tool(&format!("agenthost__builtin_{i:02}"), "Built-in host tool", &"b".repeat(550)))
            .chain(std::iter::once(mk_tool(
                "agenthost__create_automation",
                "Create automation",
                &"a".repeat(3200),
            )))
            .collect();
        let mut connectors = vec![mk_tool(
            "posthog_personal__exec",
            "[PostHog-Personal] CLI exec for PostHog analytics & queries",
            &"<example>run query</example>".repeat(1300),
        )];
        for i in 0..40 {
            let sz = if i < 6 { 3200 } else { 1100 };
            connectors.push(mk_tool(
                &format!("conn__tool_{i:02}"),
                &format!("[Conn] Tool {i}"),
                &"p".repeat(sz),
            ));
        }

        let out = pack_tools_for_budget(builtins, connectors, ANTIGRAVITY_TOOL_SCHEMA_BUDGET);
        let total: usize = out.iter().map(tool_schema_bytes).sum();
        assert!(
            total <= ANTIGRAVITY_TOOL_SCHEMA_BUDGET,
            "total={total} exceeded ANTIGRAVITY_TOOL_SCHEMA_BUDGET={ANTIGRAVITY_TOOL_SCHEMA_BUDGET}"
        );
        let names: Vec<&str> = out.iter().map(|t| t["name"].as_str().unwrap()).collect();
        // Every builtin including the 3.2 KB create_automation stays direct.
        assert!(names.contains(&"agenthost__create_automation"));
        assert!(names.contains(&TOOL_SCHEMA_TOOL));
        assert!(names.contains(&CALL_TOOL_TOOL));
        assert!(!names.contains(&"posthog_personal__exec"));
        let call_desc = out
            .iter()
            .find(|t| t["name"] == CALL_TOOL_TOOL)
            .unwrap()["description"]
            .as_str()
            .unwrap();
        assert!(call_desc.contains("posthog_personal__exec"), "{call_desc}");
    }

    #[test]
    fn harness_aware_packing_respects_native_tool_search_and_delivery_modes() {
        let builtins = vec![mk_tool("agenthost__git_fetch", "Fetch", "short")];
        let huge_text = "analytics query schema description ".repeat(400);
        let big_auto = (McpDeliveryMode::Auto, mk_tool("posthog__exec", "PostHog exec", &huge_text));
        let small_auto = (McpDeliveryMode::Auto, mk_tool("linear__list", "List issues", "tiny"));
        let forced = (McpDeliveryMode::ForceLazy, mk_tool("notion__search", "Search docs", "tiny"));
        let eager_pinned = (McpDeliveryMode::AlwaysEager, mk_tool("sentry__events", "Events", &huge_text));

        let policy_on = McpDeferralPolicy {
            claude_tool_search_pct: 5,
            defer_eager_harnesses: true,
            eager_tool_threshold_tokens: 500,
            eager_total_budget_tokens: 2_000,
        };
        let policy_off = McpDeferralPolicy {
            defer_eager_harnesses: false,
            ..policy_on.clone()
        };

        // 1. Claude Code: never double-defers Auto connectors, only defers ForceLazy.
        let claude_out = pack_tools_harness_aware(
            Some(AgentKind::Claude),
            builtins.clone(),
            vec![big_auto.clone(), small_auto.clone(), forced.clone()],
            &policy_on,
            None,
        );
        let claude_names: Vec<&str> = claude_out.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert!(claude_names.contains(&"posthog__exec"), "Claude Auto must not be double-deferred");
        assert!(claude_names.contains(&"linear__list"));
        assert!(!claude_names.contains(&"notion__search"), "ForceLazy must be deferred even on Claude");
        assert!(claude_names.contains(&CALL_TOOL_TOOL));

        // 2. OpenCode with defer_eager_harnesses=false: keeps Auto direct, defers ForceLazy.
        let oc_off = pack_tools_harness_aware(
            Some(AgentKind::Opencode),
            builtins.clone(),
            vec![big_auto.clone(), forced.clone()],
            &policy_off,
            None,
        );
        let oc_off_names: Vec<&str> = oc_off.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert!(oc_off_names.contains(&"posthog__exec"));
        assert!(!oc_off_names.contains(&"notion__search"));

        // 3. OpenCode with defer_eager_harnesses=true: defers oversized Auto, keeps AlwaysEager & small Auto.
        let oc_on = pack_tools_harness_aware(
            Some(AgentKind::Opencode),
            builtins,
            vec![big_auto, small_auto, eager_pinned],
            &policy_on,
            None,
        );
        let oc_on_names: Vec<&str> = oc_on.iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert!(!oc_on_names.contains(&"posthog__exec"), "oversized Auto tool should defer on eager harness");
        assert!(oc_on_names.contains(&"linear__list"));
        assert!(oc_on_names.contains(&"sentry__events"), "AlwaysEager stays direct on OpenCode");
        assert!(oc_on_names.contains(&TOOL_SCHEMA_TOOL));
    }
}
