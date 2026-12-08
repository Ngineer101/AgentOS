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

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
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
    // The period before is counted too, so read from its start.
    let from = p.since.map(|s| s - (now - s));
    let events = ctx.store.stat_events(from).map_err(internal)?;
    Ok(compute(&sessions, &events, p, now))
}

pub fn compute(sessions: &[Session], events: &[StatEvent], p: &StatsParams, now: i64) -> Stats {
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
            agents.push(AgentStats { agent, sessions: 0, turns: 0, turn_ms: 0 });
            agents.len() - 1
        });
        &mut agents[i]
    }
    let agent_by_session: HashMap<&str, AgentKind> = sessions.iter().map(|s| (s.session_id.as_str(), s.agent)).collect();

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
    }

    let mut began: HashMap<(&str, i64), i64> = HashMap::new();
    let mut asked_at: HashMap<&str, i64> = HashMap::new();
    let mut asked: Vec<AskedCount> = vec![];
    for e in events {
        match &e.what {
            StatWhat::TurnBegan(seq) => {
                began.insert((e.session_id.as_str(), *seq), e.ts);
            }
            StatWhat::TurnEnded(seq) => {
                // A turn ends once: a second end for the same message (the
                // agent exiting after it) finds no beginning.
                let Some(start) = began.remove(&(e.session_id.as_str(), *seq)) else { continue };
                let Some(i) = period(e.ts) else { continue };
                let ms = (e.ts - start).max(0);
                periods[i].turns += 1;
                periods[i].turn_ms += ms;
                if i == 0 {
                    if let Some(agent) = agent_by_session.get(e.session_id.as_str()) {
                        let a = agent_of(&mut agents, *agent);
                        a.turns += 1;
                        a.turn_ms += ms;
                    }
                }
            }
            StatWhat::Asked { approval_id, connector, builtin, tool, command } => {
                asked_at.insert(approval_id.as_str(), e.ts);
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
            StatWhat::Answered { approval_id, approved, by_person } => {
                let Some(at) = asked_at.remove(approval_id.as_str()) else { continue };
                if !by_person {
                    continue;
                }
                let Some(i) = period(e.ts) else { continue };
                periods[i].approvals_answered += 1;
                periods[i].approval_wait_ms += (e.ts - at).max(0);
                if *approved {
                    periods[i].approvals_approved += 1;
                }
            }
        }
    }
    // Stable: equal counts stay in the order they were first asked.
    asked.sort_by_key(|a| std::cmp::Reverse(a.count));
    asked.truncate(ASKED_MOST);
    agents.retain(|a| a.sessions > 0 || a.turns > 0);
    agents.sort_by(|a, b| b.sessions.cmp(&a.sessions).then(b.turns.cmp(&a.turns)));
    let [now_p, before_p] = periods;
    out.now = now_p;
    out.before = since.map(|_| before_p);
    out.agents = agents;
    out.asked_most = asked;
    out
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
    fn asked(id: &str, connector: &str, builtin: bool, tool: &str, command: &[&str]) -> StatWhat {
        StatWhat::Asked {
            approval_id: id.into(),
            connector: connector.into(),
            builtin,
            tool: tool.into(),
            command: command.iter().map(|s| s.to_string()).collect(),
        }
    }
    fn answered(id: &str, approved: bool, by_person: bool) -> StatWhat {
        StatWhat::Answered { approval_id: id.into(), approved, by_person }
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
            ev("d", 700, StatWhat::TurnEnded(1)),
            // Began before the period, ended in it: counted in it.
            ev("d", 900, StatWhat::TurnBegan(4)),
            ev("d", 1200, StatWhat::TurnEnded(4)),
            ev("a", 1100, StatWhat::TurnBegan(1)),
            ev("a", 1150, asked("ap1", "AgentOS", true, "run_command", &["cargo", "test"])),
            ev("a", 1250, answered("ap1", true, true)),
            ev("a", 1300, StatWhat::TurnEnded(1)),
            // The same turn ending twice counts once.
            ev("a", 1301, StatWhat::TurnEnded(1)),
            ev("c", 1900, StatWhat::TurnBegan(1)),
            ev("c", 1910, asked("ap2", "AgentOS", true, "run_command", &["cargo", "test"])),
            ev("c", 1920, answered("ap2", false, true)),
            ev("c", 1930, asked("ap3", "nano", false, "write_html", &[])),
            // Timed out: asked, but nobody answered.
            ev("c", 1940, answered("ap3", false, false)),
            ev("c", 1950, asked("ap4", "AgentOS", true, "git_push", &[])),
            // Still running: no end, not a turn yet.
        ];
        let p = StatsParams { since: Some(1000), day_start: None, days: 14 };
        let s = compute(&sessions, &events, &p, 2000);
        assert_eq!(s.since, Some(1000));
        assert_eq!(s.until, 2000);
        assert_eq!(
            s.now,
            StatsPeriod {
                sessions: 3,
                pull_requests: 2,
                turns: 2,
                turn_ms: 300 + 200,
                approvals_asked: 4,
                approvals_answered: 2,
                approvals_approved: 1,
                approval_wait_ms: 100 + 10,
            }
        );
        assert_eq!(s.now.avg_turn_ms(), Some(250));
        assert_eq!(s.now.avg_wait_ms(), Some(55));
        assert_eq!(s.before, Some(StatsPeriod { sessions: 1, pull_requests: 1, turns: 1, turn_ms: 100, ..Default::default() }));
        assert_eq!((s.sessions_ended, s.sessions_failed, s.sessions_live), (1, 1, 1));
        assert_eq!((s.prs_merged, s.prs_open, s.prs_closed, s.prs_unknown), (1, 1, 0, 0));
        assert_eq!(
            s.agents,
            vec![
                // d's turn that ended in the period counts for Claude.
                AgentStats { agent: AgentKind::Claude, sessions: 2, turns: 2, turn_ms: 500 },
                AgentStats { agent: AgentKind::Opencode, sessions: 1, turns: 0, turn_ms: 0 },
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
        let events = vec![ev("a", 10, StatWhat::TurnBegan(1)), ev("a", 40, StatWhat::TurnEnded(1))];
        let s = compute(&sessions, &events, &StatsParams::default(), 2000);
        assert_eq!(s.before, None);
        assert_eq!((s.now.sessions, s.now.turns, s.now.turn_ms), (1, 1, 30));
        assert_eq!(s.now.avg_wait_ms(), None);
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
        let p = StatsParams { since: None, day_start: Some(today), days: 3 };
        assert_eq!(compute(&sessions, &[], &p, today + day / 2).daily, vec![1, 1, 2]);
        let none = StatsParams { since: None, day_start: None, days: 3 };
        assert!(compute(&sessions, &[], &none, today).daily.is_empty());
    }
}
