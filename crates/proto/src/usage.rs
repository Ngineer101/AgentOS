//! Deep token usage, context overhead, MCP/skills attribution, and session
//! forensics (protocol 31): `usage.get`, `usage.session`, and
//! `usage.set_deferral`.

use crate::AgentKind;
use serde::{Deserialize, Serialize};

/// How a connector's tool schemas are delivered to agents (protocol 31).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpDeliveryMode {
    /// Harness-aware default: lets harnesses with native Tool Search (Claude Code)
    /// handle deferral natively; applies gateway lazy deferral to eager harnesses
    /// when enabled or capped (Antigravity's 44 KB budget).
    #[default]
    Auto,
    /// Always defer this connector's tools behind `agenthost__tool_schema` +
    /// `agenthost__call_tool` across all agents.
    ForceLazy,
    /// Keep tools eager unless an agent has a hard safety budget (Antigravity).
    AlwaysEager,
}

impl McpDeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ForceLazy => "force_lazy",
            Self::AlwaysEager => "always_eager",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "force_lazy" => Some(Self::ForceLazy),
            "always_eager" => Some(Self::AlwaysEager),
            _ => None,
        }
    }
}

/// Host-wide harness-aware MCP deferral settings (`usage.set_deferral`, admin only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpDeferralPolicy {
    /// Threshold passed as `ENABLE_TOOL_SEARCH=auto:<N>` to Claude Code (`0` uses
    /// Claude's default ~10%, `1..=50` sets auto percent, `100` forces always-on).
    #[serde(default = "default_claude_tool_search_pct")]
    pub claude_tool_search_pct: u32,
    /// When true, apply gateway lazy deferral to eager harnesses (OpenCode, Codex,
    /// Cursor) using the thresholds below. Antigravity always enforces its 44 KB cap.
    #[serde(default)]
    pub defer_eager_harnesses: bool,
    /// Defer any single connector tool larger than this many tokens on eager harnesses.
    #[serde(default = "default_eager_tool_threshold_tokens")]
    pub eager_tool_threshold_tokens: u64,
    /// Maximum total eager connector tool tokens on eager harnesses (`0` = no total cap).
    #[serde(default = "default_eager_total_budget_tokens")]
    pub eager_total_budget_tokens: u64,
}

fn default_claude_tool_search_pct() -> u32 {
    5
}
fn default_eager_tool_threshold_tokens() -> u64 {
    2_500
}
fn default_eager_total_budget_tokens() -> u64 {
    8_000
}

impl Default for McpDeferralPolicy {
    fn default() -> Self {
        Self {
            claude_tool_search_pct: default_claude_tool_search_pct(),
            defer_eager_harnesses: false,
            eager_tool_threshold_tokens: default_eager_tool_threshold_tokens(),
            eager_total_budget_tokens: default_eager_total_budget_tokens(),
        }
    }
}

/// Parameters for `usage.get`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageParams {
    /// Count from here (ms); `None` for all recorded history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// Start of today in client's local timezone (ms), for `daily` buckets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_start: Option<i64>,
    /// Number of daily buckets ending today (max 366).
    #[serde(default)]
    pub days: u32,
    /// Client UTC offset (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz_offset_ms: Option<i64>,
    /// Filter to a single workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    /// Filter to a single agent harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentKind>,
}

/// Parameters for `usage.session`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageSessionParams {
    pub session_id: String,
}

/// Granular 5-way token breakdown (preserving cache write TTL and thinking tokens).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenBreakdown {
    /// Non-cached fresh input tokens (excluding cache reads and cache writes).
    #[serde(default)]
    pub fresh_input: u64,
    /// Input tokens served from prompt cache.
    #[serde(default)]
    pub cache_read: u64,
    /// Input tokens written to prompt cache (sum of 5m + 1h when known).
    #[serde(default)]
    pub cache_write: u64,
    /// Anthropic 5-minute ephemeral cache creation tokens (from Claude JSONL).
    #[serde(default)]
    pub cache_write_5m: u64,
    /// Anthropic 1-hour extended cache creation tokens (from Claude JSONL).
    #[serde(default)]
    pub cache_write_1h: u64,
    /// Visible generated output tokens (excluding separate thought/reasoning tokens).
    #[serde(default)]
    pub output: u64,
    /// Reasoning / thinking tokens when reported separately.
    #[serde(default)]
    pub thought: u64,
}

impl TokenBreakdown {
    pub fn total_input(&self) -> u64 {
        self.fresh_input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    pub fn total_output(&self) -> u64 {
        self.output.saturating_add(self.thought)
    }

    pub fn total(&self) -> u64 {
        self.total_input().saturating_add(self.total_output())
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    pub fn cache_hit_pct(&self) -> Option<u32> {
        let denom = self.total_input();
        (denom > 0).then(|| (self.cache_read as f64 * 100.0 / denom as f64).round() as u32)
    }

    pub fn add(&mut self, other: &TokenBreakdown) {
        self.fresh_input = self.fresh_input.saturating_add(other.fresh_input);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.cache_write_5m = self.cache_write_5m.saturating_add(other.cache_write_5m);
        self.cache_write_1h = self.cache_write_1h.saturating_add(other.cache_write_1h);
        self.output = self.output.saturating_add(other.output);
        self.thought = self.thought.saturating_add(other.thought);
    }
}

/// How a cost number was determined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillingKind {
    /// Exact billed USD reported by a model gateway (Vercel AI Gateway / OpenRouter) or ACP.
    ApiExact,
    /// Pay-as-you-go API spend calculated from per-model pricing rates.
    ApiCalc,
    /// Subscription login (Claude OAuth, Codex ChatGPT, Cursor, Antigravity): API-equivalent value.
    #[default]
    SubEquiv,
}

/// Highest-fidelity telemetry source used for a session or model aggregate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetrySource {
    ClaudeJsonl,
    CodexRollout,
    GatewaySse,
    #[default]
    Acp,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DailyTokenBucket {
    pub day_start_ms: i64,
    pub tokens: TokenBreakdown,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartupContextSummary {
    /// Average raw MCP connector schema tokens across active workspaces.
    pub mcp_raw_tokens: u64,
    /// Average effective startup tokens on Claude Code (excluding native-deferred MCP tools).
    pub claude_effective_tokens: u64,
    /// Average effective startup tokens on eager harnesses.
    pub eager_effective_tokens: u64,
    pub builtins_tokens: u64,
    pub builtins_count: u32,
    pub skills_catalog_tokens: u64,
    pub memory_tokens: u64,
    pub repo_instructions_tokens: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelNativeExtras {
    pub api_calls: u32,
    pub subagent_runs: u32,
    pub subagent_tokens: u64,
    pub peak_context_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_size: Option<u64>,
    pub compactions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_tool_search_active: Option<bool>,
    pub gateway_deferred_tools: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelUsageRow {
    pub model_id: String,
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    pub source: TelemetrySource,
    pub billing: BillingKind,
    pub sessions: u32,
    pub turns: u32,
    pub tokens: TokenBreakdown,
    pub cost_usd: f64,
    pub cache_saved_usd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_ttft_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_tok_per_sec: Option<f64>,
    #[serde(default)]
    pub extras: ModelNativeExtras,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HarnessDeliveryStatus {
    pub agent: AgentKind,
    /// Short label: `"Native Tool Search"`, `"Gateway Lazy"`, `"Eager"`, `"Eager (billed API)"`.
    pub status: String,
    /// True when this harness is currently sending this schema eagerly without deferral.
    pub eager: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpToolUsage {
    pub name: String,
    pub exposed_name: String,
    pub kind: crate::ToolKind,
    pub policy: crate::ToolPolicy,
    pub raw_schema_bytes: u64,
    pub raw_schema_tokens: u64,
    pub calls: u32,
    pub errors: u32,
    pub denials: u32,
    pub truncated: u32,
    pub payload_tokens: u64,
    pub avg_payload_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_latency_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServerUsage {
    pub connector_id: String,
    pub name: String,
    pub enabled: bool,
    pub is_builtin: bool,
    pub workspace_count: u32,
    pub tools_enabled: u32,
    pub tools_total: u32,
    pub raw_schema_bytes: u64,
    pub raw_schema_tokens: u64,
    /// Schema tokens actually sent eagerly across turns in the selected period
    /// (excluding turns where Claude Tool Search or gateway deferral hid them).
    pub effective_eager_tokens: u64,
    pub eager_turns: u32,
    pub claude_native_deferred: bool,
    pub runtime_payload_tokens: u64,
    pub calls: u32,
    pub errors: u32,
    pub denials: u32,
    pub truncated: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_latency_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_latency_ms: Option<i64>,
    pub delivery_mode: McpDeliveryMode,
    #[serde(default)]
    pub per_harness: Vec<HarnessDeliveryStatus>,
    #[serde(default)]
    pub tools: Vec<McpToolUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAlertKind {
    HeavyEager,
    DeadWeight,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpAlert {
    pub connector_id: String,
    pub name: String,
    pub kind: McpAlertKind,
    pub raw_schema_tokens: u64,
    pub raw_schema_bytes: u64,
    pub eager_turns: u32,
    pub eager_tokens: u64,
    pub calls: u32,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolPayloadRow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_name: Option<String>,
    pub is_mcp: bool,
    pub calls: u32,
    pub payload_tokens: u64,
    pub avg_payload_tokens: u64,
    pub truncated: u32,
    pub errors: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_latency_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceContextBudget {
    pub workspace_id: String,
    pub name: String,
    pub scratch: bool,
    pub sessions: u32,
    pub mcp_raw_tokens: u64,
    pub builtins_tokens: u64,
    pub skills_catalog_tokens: u64,
    pub memory_tokens: u64,
    pub memory_topics: u32,
    pub memory_reads: u32,
    pub memory_read_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_instruction_file: Option<String>,
    pub repo_instruction_bytes: u64,
    pub repo_instruction_tokens: u64,
}

impl WorkspaceContextBudget {
    pub fn total_tokens(&self) -> u64 {
        self.mcp_raw_tokens
            .saturating_add(self.builtins_tokens)
            .saturating_add(self.skills_catalog_tokens)
            .saturating_add(self.memory_tokens)
            .saturating_add(self.repo_instruction_tokens)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillUsageRow {
    pub skill_id: String,
    pub name: String,
    pub scope: String,
    pub is_project: bool,
    pub catalog_tokens: u64,
    pub body_tokens: u64,
    pub file_count: u32,
    pub total_bytes: u64,
    pub invocations: u32,
    pub loaded_tokens: u64,
    pub catalog_x_turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionUsageSummary {
    pub session_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub title: String,
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    pub state: crate::SessionState,
    pub created_at: i64,
    pub active_ms: i64,
    pub wait_ms: i64,
    pub turns: u32,
    pub tokens: TokenBreakdown,
    pub cost_usd: f64,
    pub billing: BillingKind,
    pub source: TelemetrySource,
    pub is_automation: bool,
    pub subagent_count: u32,
    pub cache_busts: u32,
    pub compactions: u32,
    pub rewound_tokens: u64,
    pub rewound_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<u64>,
}

/// Complete payload returned by `usage.get`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    pub until: i64,
    pub sessions: u32,
    pub interactive_sessions: u32,
    pub automation_sessions: u32,
    pub turns: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_cache_hit_pct: Option<u32>,
    pub tokens: TokenBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_cache_hit_pct: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold_cache_hit_pct: Option<u32>,
    pub cache_busts: u32,
    /// Exact/calculated pay-as-you-go spend across API/Gateway sessions.
    pub billed_usd: f64,
    pub billed_cache_saved_usd: f64,
    #[serde(default)]
    pub billed_sources: Vec<String>,
    /// API-equivalent value across subscription logins (not directly billed).
    pub sub_equiv_usd: f64,
    pub sub_cache_saved_usd: f64,
    pub interactive_equiv_usd: f64,
    pub automation_equiv_usd: f64,
    /// Non-kept / background tokens (rewound + cancelled/error + /btw/titles/consolidation).
    pub wasted_tokens: u64,
    pub rewound_tokens: u64,
    pub rewound_count: u32,
    pub cancelled_error_tokens: u64,
    pub background_tokens: u64,
    #[serde(default)]
    pub daily: Vec<DailyTokenBucket>,
    #[serde(default)]
    pub startup_summary: StartupContextSummary,
    #[serde(default)]
    pub models: Vec<ModelUsageRow>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerUsage>,
    #[serde(default)]
    pub sandbox_tools: Vec<ToolPayloadRow>,
    #[serde(default)]
    pub heaviest_tools: Vec<ToolPayloadRow>,
    #[serde(default)]
    pub mcp_alerts: Vec<McpAlert>,
    pub mcp_total_calls: u32,
    pub mcp_ok_calls: u32,
    pub mcp_errors: u32,
    pub mcp_denials: u32,
    pub mcp_truncated: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_p50_latency_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_p95_latency_ms: Option<i64>,
    pub mcp_runtime_payload_tokens: u64,
    pub sandbox_runtime_payload_tokens: u64,
    #[serde(default)]
    pub deferral_policy: McpDeferralPolicy,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceContextBudget>,
    #[serde(default)]
    pub skills: Vec<SkillUsageRow>,
    #[serde(default)]
    pub sessions_list: Vec<SessionUsageSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TurnUsagePoint {
    pub turn_index: u32,
    pub prompt_seq: i64,
    pub ts: i64,
    pub duration_ms: i64,
    /// Peak context fill for this turn (input + cache_read + cache_write of the final API call or turn total).
    pub context_tokens: u64,
    pub tokens: TokenBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub stop_reason: String,
    pub cache_bust: bool,
    pub compaction_drop_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubagentUsageRow {
    pub call_id: String,
    pub description: String,
    pub agent_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub tool_calls: u32,
    pub duration_ms: i64,
    pub tokens: u64,
    pub report_tokens: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionInternals {
    pub tools_total: u32,
    pub tools_ok: u32,
    pub tools_failed: u32,
    pub tools_denied: u32,
    pub tools_truncated: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p50_tool_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_tool_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_approval_wait_ms: Option<i64>,
    pub sandbox_denials: u32,
    pub net_denied: u32,
    pub allowed_hosts_count: u32,
    pub is_fork: bool,
    pub checkpoints_count: u32,
    pub prompts_queued: u32,
    pub prompts_dropped: u32,
    pub events_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_current_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_peak_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_limit_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_oom_kills: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_cpu_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_bytes: Option<u64>,
}

/// Deep forensics for a single session (`usage.session`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionUsageDetail {
    pub summary: SessionUsageSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub api_calls: u32,
    pub peak_context_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_tok_per_sec: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_ttft_ms: Option<u64>,
    pub startup_baseline_tokens: u64,
    #[serde(default)]
    pub turns: Vec<TurnUsagePoint>,
    #[serde(default)]
    pub tool_payloads: Vec<ToolPayloadRow>,
    #[serde(default)]
    pub subagents: Vec<SubagentUsageRow>,
    pub side_questions_count: u32,
    pub side_and_title_tokens: u64,
    #[serde(default)]
    pub internals: SessionInternals,
}

/// Parameters for `usage.quotas` (protocol 32).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UsageQuotasParams {
    /// Bypass the host's short response cache and re-query providers now
    /// (subject to a per-provider refresh cooldown so repeated pulls don't
    /// trigger upstream rate limits).
    #[serde(default)]
    pub force: bool,
    /// Answer at once with what the host already has (protocol 34). Logins
    /// whose numbers are being read come back with `refreshing: true`, and
    /// each one follows as a `usage.quota_changed` notification when its own
    /// answer arrives. Without it the call waits for every provider.
    #[serde(default)]
    pub progressive: bool,
}

/// How a provider's quota snapshot was obtained.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaSource {
    /// Queried live from the provider's usage endpoint or CLI.
    Live,
    /// Read from the provider's local session logs (e.g. Codex rollout JSONL).
    LocalLog,
    /// No live quota API exists for this provider; local host activity only.
    LocalUsage,
    /// Provider is logged in but live quota lookup is currently unavailable.
    #[default]
    Unavailable,
}

/// One rolling or fixed quota window (e.g. 5-hour session window, 7-day weekly
/// window, or a model-specific bucket).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaWindow {
    /// Stable identifier within the provider (e.g. `"five_hour"`, `"seven_day"`).
    pub id: String,
    /// Human-readable label shown on mobile (e.g. `"5-hour"`, `"Weekly"`).
    pub label: String,
    /// Optional model group or tier subtitle (e.g. `"Gemini Models"`, `"Sonnet"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Window duration in minutes when known (`300` = 5h, `1440` = 24h, `10080` = 7d).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u32>,
    /// Percentage used in `0.0..=100.0`.
    pub used_pct: f64,
    /// Epoch milliseconds when this window resets (omitted if uninitialized/unknown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

/// Optional extra/overage credit pool (e.g. Claude Extra Usage or Codex Credits).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaCredits {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

/// Host-recorded local activity for one login over the last 24h and 7d.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalQuotaActivity {
    pub daily_tokens: u64,
    pub weekly_tokens: u64,
    pub daily_cost_usd: f64,
    pub weekly_cost_usd: f64,
    pub billing: BillingKind,
}

/// Quota snapshot for one logged-in agent account (default login or named profile).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderQuota {
    /// Stable key (`agent` for default login, or `profile_id` for a profile).
    pub id: String,
    pub agent: AgentKind,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
    /// Subscription tier/plan when known (e.g. `"Max"`, `"Pro"`, `"Plus"`, `"Team"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub source: QuotaSource,
    /// True when served from cache after a refresh failure or stale local log.
    #[serde(default)]
    pub stale: bool,
    /// Quota windows ordered from shortest to longest, then model-specific.
    #[serde(default)]
    pub windows: Vec<QuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<QuotaCredits>,
    /// Local host-tracked 24h & 7d tokens/spend for this login.
    #[serde(default)]
    pub local: LocalQuotaActivity,
    /// Epoch ms when this snapshot was measured.
    pub fetched_at: i64,
    /// Short user-facing note if live lookup failed or isn't supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The host is reading this login's numbers now; a `usage.quota_changed`
    /// notification follows (protocol 34, progressive calls only).
    #[serde(default, skip_serializing_if = "is_false")]
    pub refreshing: bool,
    /// The provider refused the stored login: signing in again is the fix
    /// (protocol 34).
    #[serde(default, skip_serializing_if = "is_false")]
    pub needs_sign_in: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Complete payload returned by `usage.quotas` (protocol 32).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageQuotasReport {
    #[serde(default)]
    pub providers: Vec<ProviderQuota>,
    pub fetched_at: i64,
    /// True when served from the host's in-memory quota cache.
    #[serde(default)]
    pub cached: bool,
}
