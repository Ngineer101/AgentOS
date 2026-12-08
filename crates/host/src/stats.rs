//! `stats.get`: the numbers on a client's Home screen, counted from the
//! sessions and the event log.
//!
//! A turn is counted in the period it finished in, an approval in the one it
//! was asked in (and its wait in the one it was answered in), a session in
//! the one it started in. A session's pull request counts with the session:
//! the host does not record when it was opened.

use crate::ctx::Ctx;
use crate::store::{StatEvent, StatWhat};
use crate::util::now_ms;
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::*;
use std::collections::HashMap;

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
const WORK_START_MS: i64 = 9 * HOUR_MS;
const WORK_END_MS: i64 = 18 * HOUR_MS;
/// How many of the things that ask most are named.
const ASKED_MOST: usize = 5;

pub fn get(ctx: &Ctx, p: &StatsParams) -> Result<Stats, RpcError> {
    let internal = |e: anyhow::Error| RpcError::internal(e.to_string());
    if p.days > MAX_STATS_DAYS {
        return Err(RpcError::invalid_params(format!("at most {MAX_STATS_DAYS} days")));
    }
    let now = now_ms();
    if p.since.is_some_and(|s| s > now) {
        return Err(RpcError::invalid_params("since is in the future"));
    }
    let sessions = ctx.store.session_list(None).map_err(internal)?;
    let workspaces = ctx.store.workspace_list_all().map_err(internal)?;
    // The period before is counted too, so read from its start.
    let from = p.since.map(|s| s - (now - s));
    let events = ctx.store.stat_events(from).map_err(internal)?;
    Ok(compute_with_workspaces(&sessions, &workspaces, &events, p, now))
}

pub fn compute(sessions: &[Session], events: &[StatEvent], p: &StatsParams, now: i64) -> Stats {
    compute_with_workspaces(sessions, &[], events, p, now)
}

pub fn compute_with_workspaces(
    sessions: &[Session],
    workspaces: &[Workspace],
    events: &[StatEvent],
    p: &StatsParams,
    now: i64,
) -> Stats {
    let since = p.since;
    let before_from = since.map(|s| s - (now - s));
    // 0: the period asked for; 1: the one before it; None: neither.
    let period = |ts: i64| -> Option<usize> {
        match since {
            None => Some(0),
            Some(s) if ts >= s => Some(0),
            Some(s) if ts >= before_from.unwrap_or(s) => Some(1),
            Some(_) => None,
        }
    };
    let mut periods = [StatsPeriod::default(), StatsPeriod::default()];
    let mut out = Stats { since, until: now, ..Default::default() };
    let mut agents: Vec<AgentStats> = vec![];
    fn agent_of(agents: &mut Vec<AgentStats>, agent: AgentKind) -> &mut AgentStats {
        let i = agents.iter().position(|a| a.agent == agent).unwrap_or_else(|| {
            agents.push(AgentStats { agent, sessions: 0, turns: 0, turn_ms: 0, tokens: TokenStats::default() });
            agents.len() - 1
        });
        &mut agents[i]
    }
    let ws_meta: HashMap<&str, (String, bool)> = workspaces
        .iter()
        .map(|w| {
            let scratch = w.kind == WorkspaceKind::Scratch;
            let name = if scratch { "Quick tasks".to_string() } else { w.name.clone() };
            (w.workspace_id.as_str(), (name, scratch))
        })
        .collect();
    let mut projects: Vec<ProjectStats> = vec![];
    fn project_of<'a>(
        projects: &'a mut Vec<ProjectStats>,
        ws_meta: &HashMap<&str, (String, bool)>,
        workspace_id: &str,
    ) -> &'a mut ProjectStats {
        let i = projects.iter().position(|p| p.workspace_id == workspace_id).unwrap_or_else(|| {
            let (name, scratch) = ws_meta
                .get(workspace_id)
                .cloned()
                .unwrap_or_else(|| (workspace_id.to_string(), false));
            projects.push(ProjectStats {
                workspace_id: workspace_id.to_string(),
                name,
                scratch,
                sessions: 0,
                pull_requests: 0,
                turns: 0,
                turn_ms: 0,
            });
            projects.len() - 1
        });
        &mut projects[i]
    }
    let session_info: HashMap<&str, (AgentKind, &str)> = sessions
        .iter()
        .map(|s| (s.session_id.as_str(), (s.agent, s.workspace_id.as_str())))
        .collect();

    let days = if p.day_start.is_some() { p.days as usize } else { 0 };
    out.daily = vec![0; days];
    for s in sessions {
        if let Some(day_start) = p.day_start {
            // Day 0 is today; a session from later than today's end counts as today.
            let back = if s.created_at >= day_start { 0 } else { (day_start - s.created_at - 1) / DAY_MS + 1 };
            if (back as usize) < days {
                out.daily[days - 1 - back as usize] += 1;
            }
        }
        let Some(i) = period(s.created_at) else { continue };
        periods[i].sessions += 1;
        if s.pull_request.is_some() {
            periods[i].pull_requests += 1;
        }
        if i != 0 {
            continue;
        }
        match s.state {
            SessionState::Ended => out.sessions_ended += 1,
            SessionState::Failed => out.sessions_failed += 1,
            _ => out.sessions_live += 1,
        }
        match s.pull_request.as_ref().map(|pr| pr.state) {
            Some(Some(PullRequestState::Merged)) => out.prs_merged += 1,
            Some(Some(PullRequestState::Open)) => out.prs_open += 1,
            Some(Some(PullRequestState::Closed)) => out.prs_closed += 1,
            Some(None) => out.prs_unknown += 1,
            None => {}
        }
        agent_of(&mut agents, s.agent).sessions += 1;
        let proj = project_of(&mut projects, &ws_meta, &s.workspace_id);
        proj.sessions += 1;
        if s.pull_request.is_some() {
            proj.pull_requests += 1;
        }
    }

    struct FinishedTurn<'a> {
        session_id: &'a str,
        period_idx: usize,
        start: i64,
        end: i64,
        tokens: TokenStats,
    }
    let mut began: HashMap<(&str, i64), i64> = HashMap::new();
    let mut finished_turns: Vec<FinishedTurn> = vec![];
    let mut asked_at: HashMap<&str, (&str, i64)> = HashMap::new();
    let mut approval_waits: HashMap<&str, Vec<(i64, i64)>> = HashMap::new();
    let mut asked: Vec<AskedCount> = vec![];
    let mut turn_intervals: Vec<(i64, i64)> = vec![];
    for e in events {
        match &e.what {
            StatWhat::TurnBegan(seq) => {
                began.insert((e.session_id.as_str(), *seq), e.ts);
            }
            StatWhat::TurnEnded { seq, tokens } => {
                // A turn ends once: a second end for the same message (the
                // agent exiting after it) finds no beginning.
                let Some(start) = began.remove(&(e.session_id.as_str(), *seq)) else { continue };
                let Some(i) = period(e.ts) else { continue };
                finished_turns.push(FinishedTurn {
                    session_id: e.session_id.as_str(),
                    period_idx: i,
                    start,
                    end: e.ts,
                    tokens: tokens.clone(),
                });
            }
            StatWhat::ToolCall => {
                if period(e.ts) == Some(0) {
                    out.tool_calls += 1;
                }
            }
            StatWhat::Prompt { remote } => {
                if period(e.ts) == Some(0) {
                    out.prompts_by_person += 1;
                    if *remote {
                        out.remote_prompts += 1;
                    }
                }
            }
            StatWhat::Asked { approval_id, connector, builtin, tool, command } => {
                asked_at.insert(approval_id.as_str(), (e.session_id.as_str(), e.ts));
                let Some(i) = period(e.ts) else { continue };
                periods[i].approvals_asked += 1;
                if i == 0 {
                    let (label, code) = asked_label(connector, *builtin, tool, command);
                    match asked.iter_mut().find(|a| a.label == label) {
                        Some(a) => a.count += 1,
                        None => asked.push(AskedCount { label, code, count: 1 }),
                    }
                }
            }
            StatWhat::Answered { approval_id, approved, by_person, remote } => {
                let Some((sid, at)) = asked_at.remove(approval_id.as_str()) else { continue };
                if e.ts > at {
                    approval_waits.entry(sid).or_default().push((at, e.ts));
                }
                if !by_person {
                    continue;
                }
                let Some(i) = period(e.ts) else { continue };
                periods[i].approvals_answered += 1;
                periods[i].approval_wait_ms += (e.ts - at).max(0);
                if *approved {
                    periods[i].approvals_approved += 1;
                }
                if i == 0 && *remote {
                    out.remote_approvals += 1;
                }
            }
        }
    }
    for turn in finished_turns {
        let waits = approval_waits.get(turn.session_id).map(Vec::as_slice).unwrap_or(&[]);
        let active = subtract_intervals(turn.start, turn.end, waits);
        let ms: i64 = active.iter().map(|&(s, e)| e - s).sum();
        periods[turn.period_idx].turns += 1;
        periods[turn.period_idx].turn_ms += ms;
        if turn.period_idx == 0 {
            for &(s, e) in &active {
                turn_intervals.push((s, e));
                if let Some(offset) = p.tz_offset_ms {
                    out.off_hours_ms += off_hours_overlap_ms(s, e, offset);
                }
            }
            out.tokens.add(&turn.tokens);
            if let Some(&(agent, ws_id)) = session_info.get(turn.session_id) {
                let a = agent_of(&mut agents, agent);
                a.turns += 1;
                a.turn_ms += ms;
                a.tokens.add(&turn.tokens);
                let proj = project_of(&mut projects, &ws_meta, ws_id);
                proj.turns += 1;
                proj.turn_ms += ms;
            }
        }
    }
    let (wall_ms, peak_concurrent) = parallelism_sweep(&turn_intervals);
    out.wall_ms = wall_ms;
    out.peak_concurrent = peak_concurrent;
    // Stable: equal counts stay in the order they were first asked.
    asked.sort_by_key(|a| std::cmp::Reverse(a.count));
    asked.truncate(ASKED_MOST);
    agents.retain(|a| a.sessions > 0 || a.turns > 0);
    agents.sort_by(|a, b| b.sessions.cmp(&a.sessions).then(b.turns.cmp(&a.turns)));
    projects.retain(|p| p.sessions > 0 || p.turns > 0);
    projects.sort_by(|a, b| {
        b.sessions
            .cmp(&a.sessions)
            .then(b.turn_ms.cmp(&a.turn_ms))
            .then(a.scratch.cmp(&b.scratch))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let [now_p, before_p] = periods;
    out.now = now_p;
    out.before = since.map(|_| before_p);
    out.agents = agents;
    out.projects = projects;
    out.asked_most = asked;
    out
}

/// Sub-intervals of `[start, end)` not covered by any interval in `waits`.
fn subtract_intervals(start: i64, end: i64, waits: &[(i64, i64)]) -> Vec<(i64, i64)> {
    if end <= start {
        return vec![];
    }
    let mut clipped: Vec<(i64, i64)> = waits
        .iter()
        .filter_map(|&(ws, we)| {
            let s = ws.max(start);
            let e = we.min(end);
            (e > s).then_some((s, e))
        })
        .collect();
    if clipped.is_empty() {
        return vec![(start, end)];
    }
    clipped.sort_unstable_by_key(|&(s, e)| (s, e));
    let mut active = Vec::new();
    let mut cur = start;
    for (ws, we) in clipped {
        if ws > cur {
            active.push((cur, ws));
        }
        cur = cur.max(we);
    }
    if cur < end {
        active.push((cur, end));
    }
    active
}

/// Union length (wall-clock ms) and peak concurrency across `[start, end)` intervals.
fn parallelism_sweep(intervals: &[(i64, i64)]) -> (i64, u32) {
    if intervals.is_empty() {
        return (0, 0);
    }
    let mut pts: Vec<(i64, i32)> = Vec::with_capacity(intervals.len() * 2);
    for &(s, e) in intervals {
        if e > s {
            pts.push((s, 1));
            pts.push((e, -1));
        }
    }
    if pts.is_empty() {
        return (0, 0);
    }
    // Sort ends (-1) before starts (+1) at identical timestamps so back-to-back
    // turns don't falsely register as concurrent.
    pts.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut active: i32 = 0;
    let mut peak: u32 = 0;
    let mut wall_ms: i64 = 0;
    let mut prev_ts = pts[0].0;
    for (ts, delta) in pts {
        if active > 0 {
            wall_ms += (ts - prev_ts).max(0);
        }
        active += delta;
        if active > 0 {
            peak = peak.max(active as u32);
        }
        prev_ts = ts;
    }
    (wall_ms, peak)
}

/// Milliseconds of `[start, end)` falling outside weekday 09:00–18:00 local time.
fn off_hours_overlap_ms(start: i64, end: i64, tz_offset_ms: i64) -> i64 {
    if end <= start {
        return 0;
    }
    let mut cur = start + tz_offset_ms;
    let stop = end + tz_offset_ms;
    let mut off = 0i64;
    while cur < stop {
        let day = cur.div_euclid(DAY_MS);
        let day_start = day * DAY_MS;
        let day_end = day_start + DAY_MS;
        let seg_end = stop.min(day_end);
        let seg_len = seg_end - cur;
        // 1970-01-01 (day 0) was Thursday (3 with Monday = 0).
        let weekday = (day + 3).rem_euclid(7);
        if weekday >= 5 {
            off += seg_len;
        } else {
            let work_s = day_start + WORK_START_MS;
            let work_e = day_start + WORK_END_MS;
            let work_overlap = (seg_end.min(work_e) - cur.max(work_s)).max(0);
            off += seg_len - work_overlap;
        }
        cur = seg_end;
    }
    off
}

/// What an approval was for, as the list of what asks most names it.
fn asked_label(connector: &str, builtin: bool, tool: &str, command: &[String]) -> (String, bool) {
    if builtin && tool == "run_command" && !command.is_empty() {
        return (command.join(" "), true);
    }
    if builtin || connector.is_empty() {
        return (tool.to_string(), true);
    }
    (format!("{connector} · {tool}"), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, agent: AgentKind, created_at: i64, state: SessionState, pr: Option<Option<PullRequestState>>) -> Session {
        Session {
            session_id: id.into(),
            workspace_id: "ws_1".into(),
            agent,
            profile_id: None,
            state,
            state_reason: None,
            acp_session_id: None,
            title: None,
            created_at,
            updated_at: created_at,
            last_seq: 0,
            archived_at: None,
            worktree: None,
            config_options: vec![],
            side_questions: false,
            commands: vec![],
            pull_request: pr.map(|state| SessionPullRequest { number: 1, url: format!("https://github.com/o/r/pull/{id}"), state }),
            automation_id: None,
            pinned_at: None,
            queue_paused: false,
            allowed_hosts: vec![],
            forked_from: None,
            approval_mode: Default::default(),
        }
    }

    fn ev(session: &str, ts: i64, what: StatWhat) -> StatEvent {
        StatEvent { session_id: session.into(), ts, what }
    }
    fn turn_end(seq: i64) -> StatWhat {
        StatWhat::TurnEnded { seq, tokens: TokenStats::default() }
    }
    fn asked(id: &str, connector: &str, builtin: bool, tool: &str, command: &[&str]) -> StatWhat {
        StatWhat::Asked {
            approval_id: id.into(),
            connector: connector.into(),
            builtin,
            tool: tool.into(),
            command: command.iter().map(|s| s.to_string()).collect(),
        }
    }
    fn answered(id: &str, approved: bool, by_person: bool, remote: bool) -> StatWhat {
        StatWhat::Answered { approval_id: id.into(), approved, by_person, remote }
    }

    #[test]
    fn counts_the_period_and_the_one_before() {
        // Now is 2000; the period is 1000..2000, the one before 0..1000.
        let sessions = vec![
            session("a", AgentKind::Claude, 1100, SessionState::Ended, Some(Some(PullRequestState::Merged))),
            session("b", AgentKind::Claude, 1500, SessionState::Idle, Some(Some(PullRequestState::Open))),
            session("c", AgentKind::Opencode, 1900, SessionState::Failed, None),
            session("d", AgentKind::Claude, 500, SessionState::Ended, Some(None)),
            session("old", AgentKind::Codex, -500, SessionState::Ended, None),
        ];
        let events = vec![
            ev("d", 600, StatWhat::TurnBegan(1)),
            ev("d", 700, turn_end(1)),
            // Began before the period, ended in it: counted in it.
            ev("d", 900, StatWhat::TurnBegan(4)),
            ev("d", 1200, turn_end(4)),
            ev("a", 1100, StatWhat::TurnBegan(1)),
            ev("a", 1150, asked("ap1", "AgentOS", true, "run_command", &["cargo", "test"])),
            ev("a", 1250, answered("ap1", true, true, true)),
            ev("a", 1300, turn_end(1)),
            // The same turn ending twice counts once.
            ev("a", 1301, turn_end(1)),
            ev("c", 1900, StatWhat::TurnBegan(1)),
            ev("c", 1910, asked("ap2", "AgentOS", true, "run_command", &["cargo", "test"])),
            ev("c", 1920, answered("ap2", false, true, false)),
            ev("c", 1930, asked("ap3", "nano", false, "write_html", &[])),
            // Timed out: asked, but nobody answered.
            ev("c", 1940, answered("ap3", false, false, false)),
            ev("c", 1950, asked("ap4", "AgentOS", true, "git_push", &[])),
            // Still running: no end, not a turn yet.
        ];
        let p = StatsParams { since: Some(1000), day_start: None, days: 14, tz_offset_ms: None };
        let s = compute(&sessions, &events, &p, 2000);
        assert_eq!(s.since, Some(1000));
        assert_eq!(s.until, 2000);
        assert_eq!(
            s.now,
            StatsPeriod {
                sessions: 3,
                pull_requests: 2,
                turns: 2,
                // Turn a ([1100, 1300)) spent [1150, 1250) waiting on ap1 -> 100ms active.
                turn_ms: 300 + 100,
                approvals_asked: 4,
                approvals_answered: 2,
                approvals_approved: 1,
                approval_wait_ms: 100 + 10,
            }
        );
        assert_eq!(s.now.avg_turn_ms(), Some(200));
        assert_eq!(s.now.avg_wait_ms(), Some(55));
        assert_eq!(s.before, Some(StatsPeriod { sessions: 1, pull_requests: 1, turns: 1, turn_ms: 100, ..Default::default() }));
        assert_eq!((s.sessions_ended, s.sessions_failed, s.sessions_live), (1, 1, 1));
        assert_eq!((s.prs_merged, s.prs_open, s.prs_closed, s.prs_unknown), (1, 1, 0, 0));
        // Active intervals: [900, 1200] and ([1100, 1150], [1250, 1300]) -> wall = 300 + 50 = 350ms, peak = 2.
        assert_eq!(s.wall_ms, 350);
        assert_eq!(s.peak_concurrent, 2);
        assert_eq!(s.remote_approvals, 1);
        assert_eq!(
            s.agents,
            vec![
                // d's turn that ended in the period counts for Claude.
                AgentStats { agent: AgentKind::Claude, sessions: 2, turns: 2, turn_ms: 400, tokens: TokenStats::default() },
                AgentStats { agent: AgentKind::Opencode, sessions: 1, turns: 0, turn_ms: 0, tokens: TokenStats::default() },
            ]
        );
        assert_eq!(
            s.asked_most,
            vec![
                AskedCount { label: "cargo test".into(), code: true, count: 2 },
                AskedCount { label: "nano · write_html".into(), code: false, count: 1 },
                AskedCount { label: "git_push".into(), code: true, count: 1 },
            ]
        );
        assert!(s.daily.is_empty());
    }

    #[test]
    fn everything_has_no_period_before() {
        let sessions = vec![session("a", AgentKind::Claude, 5, SessionState::Ended, None)];
        let events = vec![ev("a", 10, StatWhat::TurnBegan(1)), ev("a", 40, turn_end(1))];
        let s = compute(&sessions, &events, &StatsParams::default(), 2000);
        assert_eq!(s.before, None);
        assert_eq!((s.now.sessions, s.now.turns, s.now.turn_ms), (1, 1, 30));
        assert_eq!(s.now.avg_wait_ms(), None);
        assert_eq!((s.wall_ms, s.peak_concurrent), (30, 1));
    }

    #[test]
    fn sessions_per_day_end_with_today() {
        let day = DAY_MS;
        let today = 10 * day;
        let sessions = vec![
            session("t1", AgentKind::Claude, today, SessionState::Idle, None),
            session("t2", AgentKind::Claude, today + day / 2, SessionState::Idle, None),
            // The last millisecond of yesterday.
            session("y", AgentKind::Claude, today - 1, SessionState::Idle, None),
            // The first of the day before yesterday.
            session("b", AgentKind::Claude, today - 2 * day, SessionState::Idle, None),
            // Older than the three days asked for.
            session("o", AgentKind::Claude, today - 3 * day, SessionState::Idle, None),
        ];
        let p = StatsParams { since: None, day_start: Some(today), days: 3, tz_offset_ms: None };
        assert_eq!(compute(&sessions, &[], &p, today + day / 2).daily, vec![1, 1, 2]);
        let none = StatsParams { since: None, day_start: None, days: 3, tz_offset_ms: None };
        assert!(compute(&sessions, &[], &none, today).daily.is_empty());
    }

    #[test]
    fn computes_parallelism_autonomy_remote_off_hours_projects_and_tokens() {
        // 2026-12-07 is a Monday (day 20_794 since 1970-01-01 Thursday).
        let mon = 20_794 * DAY_MS;
        let sat = (20_794 + 5) * DAY_MS;
        let ws = |id: &str, name: &str, kind: WorkspaceKind| Workspace {
            workspace_id: id.into(),
            name: name.into(),
            path: format!("/tmp/{id}"),
            kind,
            network: NetworkProfile::default(),
            connectors: vec![],
            created_at: 0,
            default_agent: None,
            default_profile_id: None,
            skills: WorkspaceSkills::default(),
            memory: WorkspaceMemory::default(),
        };
        let workspaces = vec![
            ws("ws_a", "agenthost", WorkspaceKind::Repo),
            ws("ws_s", "scratch", WorkspaceKind::Scratch),
        ];
        let mut s1 = session("s1", AgentKind::Claude, mon + 10 * HOUR_MS, SessionState::Ended, Some(Some(PullRequestState::Merged)));
        s1.workspace_id = "ws_a".into();
        let mut s2 = session("s2", AgentKind::Opencode, mon + 17 * HOUR_MS, SessionState::Ended, None);
        s2.workspace_id = "ws_s".into();
        let mut s3 = session("s3", AgentKind::Claude, sat + 12 * HOUR_MS, SessionState::Ended, None);
        s3.workspace_id = "ws_a".into();
        let sessions = vec![s1, s2, s3];

        let events = vec![
            // Monday 10:00..11:00 (all work hours), 1 local prompt + 4 tool calls.
            ev("s1", mon + 10 * HOUR_MS, StatWhat::Prompt { remote: false }),
            ev("s1", mon + 10 * HOUR_MS, StatWhat::TurnBegan(1)),
            ev("s1", mon + 10 * HOUR_MS + 10, StatWhat::ToolCall),
            ev("s1", mon + 10 * HOUR_MS + 20, StatWhat::ToolCall),
            ev("s1", mon + 10 * HOUR_MS + 30, StatWhat::ToolCall),
            ev("s1", mon + 10 * HOUR_MS + 40, StatWhat::ToolCall),
            ev("s1", mon + 11 * HOUR_MS, StatWhat::TurnEnded { seq: 1, tokens: TokenStats { input: 200, cached: 800, output: 100 } }),
            // Monday 17:30..18:30 (30m work, 30m off-hours), 1 remote prompt + 1 approval answered remotely.
            ev("s2", mon + 17 * HOUR_MS + 30 * 60_000, StatWhat::Prompt { remote: true }),
            ev("s2", mon + 17 * HOUR_MS + 30 * 60_000, StatWhat::TurnBegan(1)),
            ev("s2", mon + 17 * HOUR_MS + 35 * 60_000, StatWhat::ToolCall),
            ev("s2", mon + 17 * HOUR_MS + 35 * 60_000, asked("ap1", "AgentOS", true, "git_push", &[])),
            ev("s2", mon + 17 * HOUR_MS + 36 * 60_000, answered("ap1", true, true, true)),
            ev("s2", mon + 18 * HOUR_MS + 30 * 60_000, StatWhat::TurnEnded { seq: 1, tokens: TokenStats { input: 100, cached: 300, output: 50 } }),
            // Saturday 12:00..13:00 (all off-hours) overlapping with another s1 turn 12:30..13:30.
            ev("s3", sat + 12 * HOUR_MS, StatWhat::TurnBegan(1)),
            ev("s1", sat + 12 * HOUR_MS + 30 * 60_000, StatWhat::TurnBegan(2)),
            ev("s3", sat + 13 * HOUR_MS, StatWhat::TurnEnded { seq: 1, tokens: TokenStats { input: 50, cached: 150, output: 25 } }),
            ev("s1", sat + 13 * HOUR_MS + 30 * 60_000, StatWhat::TurnEnded { seq: 2, tokens: TokenStats::default() }),
        ];

        let p = StatsParams { since: None, day_start: None, days: 0, tz_offset_ms: Some(0) };
        let st = compute_with_workspaces(&sessions, &workspaces, &events, &p, sat + 14 * HOUR_MS);

        // 4 turns: s1 1h + s2 59m (1m approval wait excluded) + s3 1h + s1 1h = 3h 59m;
        // wall = 1h + 59m + 1.5h = 3h 29m; peak = 2.
        assert_eq!(st.now.turn_ms, 3 * HOUR_MS + 59 * 60_000);
        assert_eq!(st.wall_ms, 3 * HOUR_MS + 29 * 60_000);
        assert_eq!(st.peak_concurrent, 2);
        // Off-hours: 30m on Monday evening (wait was 17:35..17:36 during work hours) + 1h + 1h on Saturday = 2.5h.
        assert_eq!(st.off_hours_ms, 2 * HOUR_MS + 30 * 60_000);
        assert_eq!(st.off_hours_pct(), Some(63));
        // Autonomy: 5 tool calls, 1 approval asked -> 80%.
        assert_eq!(st.tool_calls, 5);
        assert_eq!(st.autonomy_pct(), Some(80));
        // Remote: 2 prompts (1 remote) + 1 approval answered (1 remote) = 2/3 -> 67%.
        assert_eq!((st.prompts_by_person, st.remote_prompts, st.remote_approvals), (2, 1, 1));
        assert_eq!(st.remote_pct(), Some(67));
        // Tokens: total = (350, 1250, 175) -> 1775, cache hit = 1250/1600 = 78%.
        assert_eq!(st.tokens, TokenStats { input: 350, cached: 1250, output: 175 });
        assert_eq!(st.tokens.cache_hit_pct(), Some(78));
        // Projects: agenthost (2 sessions, 1 PR, 3h) before Quick tasks (1 session, 0 PR, 59m).
        assert_eq!(
            st.projects,
            vec![
                ProjectStats { workspace_id: "ws_a".into(), name: "agenthost".into(), scratch: false, sessions: 2, pull_requests: 1, turns: 3, turn_ms: 3 * HOUR_MS },
                ProjectStats { workspace_id: "ws_s".into(), name: "Quick tasks".into(), scratch: true, sessions: 1, pull_requests: 0, turns: 1, turn_ms: 59 * 60_000 },
            ]
        );
    }

    #[test]
    fn approval_waits_and_timeouts_are_excluded_from_agent_time() {
        // 2026-12-07 is a Monday.
        let mon = 20_794 * DAY_MS;
        let min = 60_000;
        let sessions = vec![
            session("s1", AgentKind::Claude, mon + 17 * HOUR_MS, SessionState::Ended, None),
            session("s2", AgentKind::Claude, mon + 17 * HOUR_MS, SessionState::Ended, None),
        ];
        let events = vec![
            // s1 runs 17:55..18:10 (15m total), pauses 17:58..18:08 (10m timeout across 18:00 boundary)
            // plus an overlapping approval 18:00..18:05 (merged, not double-subtracted).
            // Active work: [17:55, 17:58) = 3m work hours, [18:08, 18:10) = 2m off-hours -> 5m total.
            ev("s1", mon + 17 * HOUR_MS + 55 * min, StatWhat::TurnBegan(1)),
            ev("s1", mon + 17 * HOUR_MS + 58 * min, asked("ap1", "AgentOS", true, "git_push", &[])),
            ev("s1", mon + 18 * HOUR_MS, asked("ap2", "AgentOS", true, "git_fetch", &[])),
            ev("s1", mon + 18 * HOUR_MS + 5 * min, answered("ap2", false, false, false)),
            ev("s1", mon + 18 * HOUR_MS + 8 * min, answered("ap1", false, false, false)),
            ev("s1", mon + 18 * HOUR_MS + 10 * min, turn_end(1)),
            // s2 runs 17:59..18:07 (8m) purely while s1 is blocked waiting on approval.
            // Peak concurrency should be 1, not 2!
            ev("s2", mon + 17 * HOUR_MS + 59 * min, StatWhat::TurnBegan(1)),
            ev("s2", mon + 18 * HOUR_MS + 7 * min, turn_end(1)),
        ];
        let p = StatsParams { since: None, day_start: None, days: 0, tz_offset_ms: Some(0) };
        let st = compute(&sessions, &events, &p, mon + 19 * HOUR_MS);
        // Active work: s1 5m + s2 8m = 13m (no overlap, so wall_ms == 13m and peak == 1).
        assert_eq!(st.now.turns, 2);
        assert_eq!(st.now.turn_ms, 13 * min);
        assert_eq!(st.wall_ms, 13 * min);
        assert_eq!(st.peak_concurrent, 1);
        // Off-hours: s1 [18:08, 18:10) = 2m + s2 [18:00, 18:07) = 7m -> 9m (the 8m off-hours timeout is excluded).
        assert_eq!(st.off_hours_ms, 9 * min);
    }

    #[test]
    fn parses_acp_and_anthropic_usage_shapes() {
        use crate::store::parse_usage;
        use serde_json::json;

        // ACP style: inputTokens includes cachedReadTokens.
        assert_eq!(
            parse_usage(&json!({"inputTokens": 1000, "cachedReadTokens": 800, "outputTokens": 200, "totalTokens": 1200})),
            TokenStats { input: 200, cached: 800, output: 200 }
        );
        // Anthropic SDK style: input_tokens excludes cache_read + cache_creation.
        assert_eq!(
            parse_usage(&json!({"input_tokens": 200, "cache_read_input_tokens": 800, "cache_creation_input_tokens": 100, "output_tokens": 200, "total_tokens": 1300})),
            TokenStats { input: 300, cached: 800, output: 200 }
        );
        // Thought tokens folded into output when separate from outputTokens.
        assert_eq!(
            parse_usage(&json!({"inputTokens": 500, "outputTokens": 100, "thoughtTokens": 50, "totalTokens": 650})),
            TokenStats { input: 500, cached: 0, output: 150 }
        );
        // Null / empty.
        assert_eq!(parse_usage(&serde_json::Value::Null), TokenStats::default());
    }
}
