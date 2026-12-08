//! Usage numbers for a client's Home screen (protocol 23): how many sessions
//! and pull requests, how long turns took and how long approvals waited,
//! counted by the host from its own log.

use crate::AgentKind;
use serde::{Deserialize, Serialize};

/// Most days `stats.get` counts sessions per day for.
pub const MAX_STATS_DAYS: u32 = 366;

/// `stats.get`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StatsParams {
    /// Count from here (ms); `None` for everything the host remembers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// When today began where the client is (ms): `daily` ends with the day
    /// that starts here. Without it `daily` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_start: Option<i64>,
    /// How many days `daily` covers, today included.
    #[serde(default)]
    pub days: u32,
    /// Client's local UTC offset (ms, e.g. +3_600_000 for UTC+1): used for
    /// off-hours work outside weekday 09:00–18:00 local time (protocol 29).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz_offset_ms: Option<i64>,
}

/// What `stats.get` answers.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Stats {
    /// The period counted: `since` as asked, up to `until` (now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    pub until: i64,
    pub now: StatsPeriod,
    /// The same numbers for the period of equal length just before `since`,
    /// to compare with. `None` when `since` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<StatsPeriod>,
    /// Sessions started in the period, by where they stand now.
    pub sessions_ended: u32,
    pub sessions_failed: u32,
    pub sessions_live: u32,
    /// Pull requests opened by sessions started in the period, by where they
    /// stand as the host last saw them (`unknown`: not looked at yet).
    pub prs_merged: u32,
    pub prs_open: u32,
    pub prs_closed: u32,
    pub prs_unknown: u32,
    /// Per agent, busiest first.
    #[serde(default)]
    pub agents: Vec<AgentStats>,
    /// What asked for approval most often, most first (at most five).
    #[serde(default)]
    pub asked_most: Vec<AskedCount>,
    /// Sessions started on each of the `days` days ending today, oldest first.
    #[serde(default)]
    pub daily: Vec<u32>,
    /// Merged non-overlapping wall-clock time across turns finished in `now`
    /// (ms), for parallelism (`now.turn_ms / wall_ms`). Protocol 29.
    #[serde(default)]
    pub wall_ms: i64,
    /// Most turns running at the same instant in `now`. Protocol 29.
    #[serde(default)]
    pub peak_concurrent: u32,
    /// Agent turn time in `now` falling outside weekday 09:00–18:00 local time
    /// (ms), when `tz_offset_ms` was supplied. Protocol 29.
    #[serde(default)]
    pub off_hours_ms: i64,
    /// Tool calls recorded in `now`, for autonomy (`(tool_calls - approvals_asked) / tool_calls`).
    /// Protocol 29.
    #[serde(default)]
    pub tool_calls: u32,
    /// Human prompts sent in `now` (excluding automations). Protocol 29.
    #[serde(default)]
    pub prompts_by_person: u32,
    /// Human prompts sent from paired remote devices in `now`. Protocol 29.
    #[serde(default)]
    pub remote_prompts: u32,
    /// Approvals answered by a person from paired remote devices in `now`. Protocol 29.
    #[serde(default)]
    pub remote_approvals: u32,
    /// Per workspace / project, busiest first. Protocol 29.
    #[serde(default)]
    pub projects: Vec<ProjectStats>,
    /// Total token usage across turns finished in `now`. Protocol 29.
    #[serde(default)]
    pub tokens: TokenStats,
}

impl Stats {
    /// Agent work divided by non-overlapping wall-clock time (`>= 1.0`).
    pub fn parallelism(&self) -> Option<f64> {
        (self.now.turns > 0 && self.wall_ms > 0)
            .then(|| (self.now.turn_ms as f64 / self.wall_ms as f64).max(1.0))
    }

    /// Share of tool calls that ran without asking for approval (`0..=100`).
    pub fn autonomy_pct(&self) -> Option<u32> {
        (self.tool_calls > 0).then(|| {
            let auto = self.tool_calls.saturating_sub(self.now.approvals_asked);
            (auto as f64 * 100.0 / self.tool_calls as f64).round() as u32
        })
    }

    /// Average finished turns per approval asked.
    pub fn turns_per_approval(&self) -> Option<f64> {
        (self.now.turns > 0 && self.now.approvals_asked > 0)
            .then(|| self.now.turns as f64 / self.now.approvals_asked as f64)
    }

    /// Share of human interactions (prompts + approval answers) handled from
    /// paired remote devices (`0..=100`).
    pub fn remote_pct(&self) -> Option<u32> {
        let total = self.now.approvals_answered + self.prompts_by_person;
        let remote = (self.remote_approvals + self.remote_prompts).min(total);
        (total > 0).then(|| (remote as f64 * 100.0 / total as f64).round() as u32)
    }

    /// Share of agent turn time outside weekday 09:00–18:00 local time (`0..=100`).
    pub fn off_hours_pct(&self) -> Option<u32> {
        (self.now.turn_ms > 0).then(|| {
            let off = self.off_hours_ms.clamp(0, self.now.turn_ms);
            (off as f64 * 100.0 / self.now.turn_ms as f64).round() as u32
        })
    }
}

/// The numbers that compare between two periods.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StatsPeriod {
    /// Sessions started.
    pub sessions: u32,
    /// Sessions started that opened a pull request.
    pub pull_requests: u32,
    /// Turns that finished, and how long they took together: from the agent
    /// starting on a message to its reply being complete, excluding time
    /// paused waiting for approvals.
    pub turns: u32,
    pub turn_ms: i64,
    /// Approvals asked for.
    pub approvals_asked: u32,
    /// Those a person answered (not timed out, not withdrawn), how many of
    /// them were approved, and how long they waited together.
    pub approvals_answered: u32,
    pub approvals_approved: u32,
    pub approval_wait_ms: i64,
}

impl StatsPeriod {
    /// The average turn (ms), when there was one.
    pub fn avg_turn_ms(&self) -> Option<i64> {
        (self.turns > 0).then(|| self.turn_ms / self.turns as i64)
    }
    /// The average wait for an answer to an approval (ms), when there was one.
    pub fn avg_wait_ms(&self) -> Option<i64> {
        (self.approvals_answered > 0).then(|| self.approval_wait_ms / self.approvals_answered as i64)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentStats {
    pub agent: AgentKind,
    pub sessions: u32,
    pub turns: u32,
    pub turn_ms: i64,
    /// Token usage across turns finished by this agent in `now` (protocol 29).
    #[serde(default)]
    pub tokens: TokenStats,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectStats {
    pub workspace_id: String,
    pub name: String,
    /// True for the Quick tasks / scratch workspace.
    #[serde(default)]
    pub scratch: bool,
    pub sessions: u32,
    pub pull_requests: u32,
    pub turns: u32,
    pub turn_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TokenStats {
    /// Fresh (non-cached) input tokens.
    #[serde(default)]
    pub input: u64,
    /// Input tokens served from prompt cache.
    #[serde(default)]
    pub cached: u64,
    /// Generated output (including reasoning/thought) tokens.
    #[serde(default)]
    pub output: u64,
}

impl TokenStats {
    pub fn total(&self) -> u64 {
        self.input + self.cached + self.output
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Share of input tokens served from prompt cache (`0..=100`).
    pub fn cache_hit_pct(&self) -> Option<u32> {
        let denom = self.input + self.cached;
        (denom > 0).then(|| (self.cached as f64 * 100.0 / denom as f64).round() as u32)
    }

    pub fn add(&mut self, other: &TokenStats) {
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AskedCount {
    /// "git_push", "cargo test", "nano · write_html".
    pub label: String,
    /// Shown in a monospaced face: a command or a tool's own name.
    #[serde(default)]
    pub code: bool,
    pub count: u32,
}
