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
}

/// The numbers that compare between two periods.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StatsPeriod {
    /// Sessions started.
    pub sessions: u32,
    /// Sessions started that opened a pull request.
    pub pull_requests: u32,
    /// Turns that finished, and how long they took together: from the agent
    /// starting on a message to its reply being complete.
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
