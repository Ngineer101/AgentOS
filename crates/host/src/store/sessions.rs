//! Session records and metadata updates.

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};
use serde_json::Value;

use crate::title::TitleSource;

use super::{enum_parse, enum_str, json_parse, Store};

pub(super) fn row_session(r: &Row) -> rusqlite::Result<Session> {
    Ok(Session {
        session_id: r.get(0)?,
        workspace_id: r.get(1)?,
        agent: enum_parse(&r.get::<_, String>(2)?)?,
        state: enum_parse(&r.get::<_, String>(3)?)?,
        state_reason: r.get(4)?,
        acp_session_id: r.get(5)?,
        title: r.get(6)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
        last_seq: r.get(9)?,
        profile_id: r.get(10)?,
        archived_at: r.get(11)?,
        worktree: match (r.get::<_, Option<String>>(12)?, r.get::<_, Option<String>>(13)?) {
            (Some(path), Some(branch)) => Some(SessionWorktree { path, branch }),
            _ => None,
        },
        config_options: match r.get::<_, Option<String>>(14)? {
            Some(j) => json_parse(&j)?,
            None => vec![],
        },
        side_questions: r.get::<_, Option<i64>>(15)?.unwrap_or(0) != 0,
        automation_id: r.get(16)?,
        pull_request: match (r.get::<_, Option<i64>>(17)?, r.get::<_, Option<String>>(18)?) {
            (Some(n), Some(url)) => Some(SessionPullRequest {
                number: n as u64,
                url,
                state: r.get::<_, Option<String>>(20)?.as_deref().map(enum_parse).transpose()?,
            }),
            _ => None,
        },
        pinned_at: r.get(19)?,
        queue_paused: r.get::<_, Option<i64>>(21)?.unwrap_or(0) != 0,
        commands: match r.get::<_, Option<String>>(22)? {
            Some(j) => json_parse(&j)?,
            None => vec![],
        },
        approval_mode: r.get::<_, Option<String>>(23)?.as_deref().map(enum_parse).transpose()?.unwrap_or_default(),
        allowed_hosts: match r.get::<_, Option<String>>(24)? {
            Some(j) => json_parse(&j)?,
            None => vec![],
        },
        forked_from: match r.get::<_, Option<String>>(25)? {
            Some(session_id) => Some(SessionForkOrigin {
                session_id,
                title: r.get(26)?,
                branch: r.get(27)?,
            }),
            None => None,
        },
    })
}
const SESSION_COLS: &str = "session_id, workspace_id, agent, state, state_reason, acp_session_id, title, created_at, updated_at, last_seq, profile_id, archived_at, worktree_path, worktree_branch, config_options, side_questions, automation_id, pr_number, pr_url, pinned_at, pr_state";
/// [`SESSION_COLS`] to read: the title shown is the user's, else the host's.
pub(super) const SESSION_SELECT: &str = "session_id, workspace_id, agent, state, state_reason, acp_session_id, COALESCE(title, auto_title), created_at, updated_at, last_seq, profile_id, archived_at, worktree_path, worktree_branch, config_options, side_questions, automation_id, pr_number, pr_url, pinned_at, pr_state, queue_paused, commands, approval_mode, allowed_hosts, forked_from_session_id, forked_from_title, forked_from_branch";

impl Store {
    // ---- sessions ----

    pub fn session_insert(&self, s: &Session) -> Result<()> {
        self.db().execute(
            &format!("INSERT INTO sessions ({SESSION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)"),
            params![
                s.session_id,
                s.workspace_id,
                enum_str(&s.agent),
                enum_str(&s.state),
                s.state_reason,
                s.acp_session_id,
                s.title,
                s.created_at,
                s.updated_at,
                s.last_seq,
                s.profile_id,
                s.archived_at,
                s.worktree.as_ref().map(|w| w.path.clone()),
                s.worktree.as_ref().map(|w| w.branch.clone()),
                serde_json::to_string(&s.config_options)?,
                s.side_questions as i64,
                s.automation_id,
                s.pull_request.as_ref().map(|p| p.number as i64),
                s.pull_request.as_ref().map(|p| p.url.clone()),
                s.pinned_at,
                s.pull_request.as_ref().and_then(|p| p.state.as_ref()).map(enum_str)
            ],
        )?;
        Ok(())
    }

    pub fn session_get(&self, id: &str) -> Result<Option<Session>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {SESSION_SELECT} FROM sessions WHERE session_id = ?1"),
                params![id],
                row_session,
            )
            .optional()?)
    }

    /// Pin a session (at `at`, ms) or with `None` unpin it. Returns whether it exists.
    pub fn session_set_pinned(&self, id: &str, at: Option<i64>) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE sessions SET pinned_at = ?2 WHERE session_id = ?1",
            params![id, at],
        )? > 0)
    }

    /// Returns whether the session exists.
    pub fn session_set_approval_mode(&self, id: &str, mode: ApprovalMode) -> Result<bool> {
        let v = (!mode.is_ask()).then(|| enum_str(&mode));
        Ok(self.db().execute(
            "UPDATE sessions SET approval_mode = ?2 WHERE session_id = ?1",
            params![id, v],
        )? > 0)
    }

    pub fn session_set_title(&self, id: &str, title: Option<&str>) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE sessions SET title = ?2 WHERE session_id = ?1",
            params![id, title],
        )? > 0)
    }

    /// Set the host's own title for a session, unless it has one from a
    /// better source (see [`TitleSource`]), or, from a message, any at all. Returns whether the title shown
    /// changed (it doesn't while the user's own title stands).
    pub fn session_set_auto_title(&self, id: &str, title: &str, source: TitleSource) -> Result<bool> {
        let db = self.db();
        let Some((user, current, from)) = db
            .query_row(
                "SELECT title, auto_title, auto_title_source FROM sessions WHERE session_id = ?1",
                params![id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
            )
            .optional()?
        else {
            return Ok(false);
        };
        if from.as_deref().and_then(TitleSource::parse).is_some_and(|f| f > source) {
            return Ok(false);
        }
        // Only the first message names a session, not every one.
        if source == TitleSource::Prompt && current.is_some() {
            return Ok(false);
        }
        if current.as_deref() == Some(title) && from.as_deref() == Some(source.as_str()) {
            return Ok(false);
        }
        db.execute(
            "UPDATE sessions SET auto_title = ?2, auto_title_source = ?3 WHERE session_id = ?1",
            params![id, title, source.as_str()],
        )?;
        Ok(user.is_none() && current.as_deref() != Some(title))
    }

    /// Whether a session still wants a better title than it has: the user
    /// hasn't named it and the host has only its first message (or nothing).
    pub fn session_wants_title(&self, id: &str) -> Result<bool> {
        Ok(self
            .db()
            .query_row(
                "SELECT title IS NULL AND (auto_title_source IS NULL OR auto_title_source = ?2) FROM sessions WHERE session_id = ?1",
                params![id, TitleSource::Prompt.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// The text of a session's first message, if it has one.
    pub fn first_prompt_text(&self, id: &str) -> Result<Option<String>> {
        let payload: Option<String> = self
            .db()
            .query_row(
                "SELECT payload FROM events WHERE session_id = ?1 AND type = 'prompt' ORDER BY seq LIMIT 1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(payload
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .and_then(|v| v["text"].as_str().map(str::to_string)))
    }

    /// Title, from its first message, every session that has neither the
    /// user's title nor the host's (those from before the host titled them).
    pub fn backfill_prompt_titles(&self) -> Result<usize> {
        let ids: Vec<String> = {
            let db = self.db();
            let mut st = db.prepare(
                "SELECT session_id FROM sessions WHERE title IS NULL AND auto_title IS NULL",
            )?;
            let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let mut n = 0;
        for id in ids {
            let Some(t) = self.first_prompt_text(&id)?.as_deref().and_then(crate::title::from_prompt) else {
                continue;
            };
            self.session_set_auto_title(&id, &t, TitleSource::Prompt)?;
            n += 1;
        }
        Ok(n)
    }

    /// Clear the host's auto-generated title (keeping any user-given `title`),
    /// used when rewinding the very first prompt of a session.
    pub fn session_clear_auto_title(&self, id: &str) -> Result<bool> {
        let db = self.db();
        let has_user: Option<String> = db
            .query_row(
                "SELECT title FROM sessions WHERE session_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let changed = db.execute(
            "UPDATE sessions SET auto_title = NULL, auto_title_source = NULL WHERE session_id = ?1 AND auto_title IS NOT NULL",
            params![id],
        )? > 0;
        Ok(changed && has_user.is_none())
    }

    /// Whether any active turn in the current agent's conversation received
    /// host-injected context (`<workspace-memory>` or `<session-handoff>`).
    pub fn session_had_injected_context(&self, id: &str) -> Result<bool> {
        let events = self.events_after(id, 0, usize::MAX)?;
        let active = active_events(&events);
        let seam = crate::handoff::seam(&active).unwrap_or(0);
        Ok(active.iter().any(|e| {
            e.seq > seam
                && e.kind == EventType::SessionState
                && e.payload["state"] == "running"
                && (!e.payload["memory"].is_null() || e.payload["handoff_brief"] == true)
        }))
    }

    /// Archive (`Some(time)`) or unarchive (`None`) a session.
    pub fn session_set_archived(&self, id: &str, at: Option<i64>) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE sessions SET archived_at = ?2 WHERE session_id = ?1",
            params![id, at],
        )? > 0)
    }

    /// Every session (archived ones included), or one workspace's.
    pub fn session_list(&self, workspace_id: Option<&str>) -> Result<Vec<Session>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {SESSION_SELECT} FROM sessions WHERE (?1 IS NULL OR workspace_id = ?1) ORDER BY created_at"
        ))?;
        let rows = st
            .query_map(params![workspace_id], row_session)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Record the worktree a session works in, and where in it.
    pub fn session_set_worktree(&self, id: &str, wt: &SessionWorktree, subdir: &str) -> Result<()> {
        self.db().execute(
            "UPDATE sessions SET worktree_path = ?2, worktree_branch = ?3, worktree_subdir = ?4 WHERE session_id = ?1",
            params![id, wt.path, wt.branch, subdir],
        )?;
        Ok(())
    }

    /// The workspace's folder inside the repository, relative to the worktree's top.
    pub fn session_worktree_subdir(&self, id: &str) -> Result<String> {
        Ok(self
            .db()
            .query_row(
                "SELECT worktree_subdir FROM sessions WHERE session_id = ?1",
                params![id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .unwrap_or_default())
    }

    pub fn session_set_config_options(&self, id: &str, options: &[SessionConfigOption]) -> Result<()> {
        self.db().execute(
            "UPDATE sessions SET config_options = ?2 WHERE session_id = ?1",
            params![id, serde_json::to_string(options)?],
        )?;
        Ok(())
    }

    pub fn session_set_commands(&self, id: &str, commands: &[SessionCommand]) -> Result<()> {
        self.db().execute(
            "UPDATE sessions SET commands = ?2 WHERE session_id = ?1",
            params![id, serde_json::to_string(commands)?],
        )?;
        Ok(())
    }

    /// Let a session reach `entry` (`name:port`); false when it already could.
    pub fn session_allow_host(&self, id: &str, entry: &str) -> Result<bool> {
        let db = self.db();
        let tx = db.unchecked_transaction()?;
        let cur: Option<String> = tx.query_row(
            "SELECT allowed_hosts FROM sessions WHERE session_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let mut hosts: Vec<String> = match cur {
            Some(j) => serde_json::from_str(&j)?,
            None => vec![],
        };
        if hosts.iter().any(|h| h == entry) {
            return Ok(false);
        }
        hosts.push(entry.to_string());
        tx.execute(
            "UPDATE sessions SET allowed_hosts = ?2 WHERE session_id = ?1",
            params![id, serde_json::to_string(&hosts)?],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn session_set_side_questions(&self, id: &str, on: bool) -> Result<()> {
        self.db().execute(
            "UPDATE sessions SET side_questions = ?2 WHERE session_id = ?1",
            params![id, on as i64],
        )?;
        Ok(())
    }

    /// Record the pull request a session opened.
    pub fn session_set_pull_request(&self, id: &str, pr: &SessionPullRequest) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE sessions SET pr_number = ?2, pr_url = ?3, pr_state = ?4 WHERE session_id = ?1",
            params![id, pr.number as i64, pr.url, pr.state.as_ref().map(enum_str)],
        )? > 0)
    }

    /// Record where the session's pull request stands, if it is still `url`
    /// (the session may have opened another meanwhile).
    pub fn session_set_pull_request_state(&self, id: &str, url: &str, state: PullRequestState) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE sessions SET pr_state = ?3 WHERE session_id = ?1 AND pr_url = ?2",
            params![id, url, enum_str(&state)],
        )? > 0)
    }

    pub fn session_set_acp_id(&self, id: &str, acp_id: &str) -> Result<()> {
        self.db().execute(
            "UPDATE sessions SET acp_session_id = ?2 WHERE session_id = ?1",
            params![id, acp_id],
        )?;
        Ok(())
    }

    /// Hand the session to another login (`session.handoff`): it has no
    /// conversation with that agent yet, and what the old agent said of
    /// itself (settings, commands, side questions) no longer holds.
    pub fn session_handoff(&self, id: &str, agent: AgentKind, profile_id: Option<&str>) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE sessions SET agent = ?2, profile_id = ?3, acp_session_id = NULL, config_options = '[]', commands = NULL, side_questions = 0
             WHERE session_id = ?1",
            params![id, enum_str(&agent), profile_id],
        )? > 0)
    }

    /// The seq up to which the session's agent is owed a brief of the log
    /// (see [`crate::handoff`]), if it is.
    pub fn session_brief_seq(&self, id: &str) -> Result<Option<i64>> {
        Ok(self
            .db()
            .query_row("SELECT brief_seq FROM sessions WHERE session_id = ?1", params![id], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten())
    }

    pub fn session_set_brief_seq(&self, id: &str, seq: Option<i64>) -> Result<()> {
        self.db().execute("UPDATE sessions SET brief_seq = ?2 WHERE session_id = ?1", params![id, seq])?;
        Ok(())
    }

    /// Whether the session's waiting prompts are held back. Returns whether
    /// that changed.
    pub fn session_set_queue_paused(&self, session_id: &str, paused: bool) -> Result<bool> {
        let n = self.db().execute(
            "UPDATE sessions SET queue_paused = ?2 WHERE session_id = ?1 AND COALESCE(queue_paused, 0) != ?2",
            params![session_id, paused as i64],
        )?;
        Ok(n > 0)
    }

    pub fn session_set_automation(&self, session_id: &str, automation_id: &str) -> Result<()> {
        self.db().execute(
            "UPDATE sessions SET automation_id = ?2 WHERE session_id = ?1",
            params![session_id, automation_id],
        )?;
        Ok(())
    }

    pub fn session_set_allowed_hosts(&self, session_id: &str, hosts: &[String]) -> Result<()> {
        if hosts.is_empty() {
            return Ok(());
        }
        self.db().execute(
            "UPDATE sessions SET allowed_hosts = ?2 WHERE session_id = ?1",
            params![session_id, serde_json::to_string(hosts)?],
        )?;
        Ok(())
    }

    pub fn session_forked_base_seq(&self, session_id: &str) -> Result<i64> {
        Ok(self
            .db()
            .query_row(
                "SELECT COALESCE(forked_base_seq, 0) FROM sessions WHERE session_id = ?1",
                params![session_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Whether the session has at least one active (non-rewound) completed turn
    /// or agent message.
    pub fn session_has_turns(&self, session_id: &str) -> Result<bool> {
        let events = self.events_after(session_id, 0, usize::MAX)?;
        Ok(agenthost_proto::active_events(&events).into_iter().any(|e| {
            matches!(e.kind, EventType::TurnEnd | EventType::AgentMessage)
        }))
    }

    /// Record a forkable cursor (and optional git tree checkpoint) for a session.
    pub fn checkpoint_upsert(&self, cp: &SessionCheckpoint) -> Result<()> {
        self.db().execute(
            "INSERT INTO session_checkpoints
                (session_id, cursor_id, cutoff_seq, prompt_seq, acp_session_id, head_commit, tree_sha, ref_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(session_id, cursor_id) DO UPDATE SET
                cutoff_seq = excluded.cutoff_seq,
                prompt_seq = excluded.prompt_seq,
                acp_session_id = COALESCE(excluded.acp_session_id, session_checkpoints.acp_session_id),
                head_commit = COALESCE(excluded.head_commit, session_checkpoints.head_commit),
                tree_sha = COALESCE(excluded.tree_sha, session_checkpoints.tree_sha),
                ref_name = COALESCE(excluded.ref_name, session_checkpoints.ref_name)",
            params![
                cp.session_id,
                cp.cursor_id,
                cp.cutoff_seq,
                cp.prompt_seq,
                cp.acp_session_id,
                cp.head_commit,
                cp.tree_sha,
                cp.ref_name,
                cp.created_at,
            ],
        )?;
        Ok(())
    }

    /// Look up one forkable cursor (and its git checkpoint, if still present).
    pub fn checkpoint_get(&self, session_id: &str, cursor_id: &str) -> Result<Option<SessionCheckpoint>> {
        Ok(self
            .db()
            .query_row(
                "SELECT session_id, cursor_id, cutoff_seq, prompt_seq, acp_session_id, head_commit, tree_sha, ref_name, created_at
                 FROM session_checkpoints WHERE session_id = ?1 AND cursor_id = ?2",
                params![session_id, cursor_id],
                |r| {
                    Ok(SessionCheckpoint {
                        session_id: r.get(0)?,
                        cursor_id: r.get(1)?,
                        cutoff_seq: r.get(2)?,
                        prompt_seq: r.get(3)?,
                        acp_session_id: r.get(4)?,
                        head_commit: r.get(5)?,
                        tree_sha: r.get(6)?,
                        ref_name: r.get(7)?,
                        created_at: r.get(8)?,
                    })
                },
            )
            .optional()?)
    }

    /// Record a pre-turn git checkpoint keyed by `prompt_seq` (captured before
    /// every turn, even for agents that do not emit ACP cursors).
    pub fn turn_checkpoint_upsert(&self, cp: &TurnCheckpoint) -> Result<()> {
        self.db().execute(
            "INSERT INTO session_turn_checkpoints
                (session_id, prompt_seq, cutoff_seq, head_commit, tree_sha, ref_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(session_id, prompt_seq) DO UPDATE SET
                cutoff_seq = excluded.cutoff_seq,
                head_commit = COALESCE(excluded.head_commit, session_turn_checkpoints.head_commit),
                tree_sha = COALESCE(excluded.tree_sha, session_turn_checkpoints.tree_sha),
                ref_name = COALESCE(excluded.ref_name, session_turn_checkpoints.ref_name)",
            params![
                cp.session_id,
                cp.prompt_seq,
                cp.cutoff_seq,
                cp.head_commit,
                cp.tree_sha,
                cp.ref_name,
                cp.created_at,
            ],
        )?;
        Ok(())
    }

    /// Look up the pre-turn checkpoint for a sent prompt.
    pub fn turn_checkpoint_get(&self, session_id: &str, prompt_seq: i64) -> Result<Option<TurnCheckpoint>> {
        Ok(self
            .db()
            .query_row(
                "SELECT session_id, prompt_seq, cutoff_seq, head_commit, tree_sha, ref_name, created_at
                 FROM session_turn_checkpoints WHERE session_id = ?1 AND prompt_seq = ?2",
                params![session_id, prompt_seq],
                |r| {
                    Ok(TurnCheckpoint {
                        session_id: r.get(0)?,
                        prompt_seq: r.get(1)?,
                        cutoff_seq: r.get(2)?,
                        head_commit: r.get(3)?,
                        tree_sha: r.get(4)?,
                        ref_name: r.get(5)?,
                        created_at: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    /// Delete cursor and turn checkpoint rows invalidated by an in-place rewind
    /// back to `cutoff_seq` (keeping cursors at or before `cutoff_seq`).
    pub fn checkpoints_prune_after(
        &self,
        session_id: &str,
        cutoff_seq: i64,
        replaced_prompt_seq: i64,
    ) -> Result<()> {
        let db = self.db();
        db.execute(
            "DELETE FROM session_checkpoints WHERE session_id = ?1 AND cutoff_seq > ?2",
            params![session_id, cutoff_seq],
        )?;
        db.execute(
            "DELETE FROM session_turn_checkpoints WHERE session_id = ?1 AND (cutoff_seq > ?2 OR prompt_seq > ?2 OR prompt_seq = ?3)",
            params![session_id, cutoff_seq, replaced_prompt_seq],
        )?;
        Ok(())
    }

    /// Clear git tree pointers for a session's checkpoints (called when its
    /// private checkpoint refs are deleted on archive; the cursor rows stay so
    /// conversation-only forks still know `cutoff_seq`).
    pub fn checkpoint_clear_trees(&self, session_id: &str) -> Result<()> {
        let db = self.db();
        db.execute(
            "UPDATE session_checkpoints SET head_commit = NULL, tree_sha = NULL, ref_name = NULL WHERE session_id = ?1",
            params![session_id],
        )?;
        db.execute(
            "UPDATE session_turn_checkpoints SET head_commit = NULL, tree_sha = NULL, ref_name = NULL WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(())
    }
}

/// A recorded forkable cursor and optional git tree snapshot for a session.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionCheckpoint {
    pub session_id: String,
    pub cursor_id: String,
    /// Last event `seq` in the parent session included when forking at this cursor.
    pub cutoff_seq: i64,
    /// Prompt event `seq` that this cursor sits before/after, if known.
    pub prompt_seq: Option<i64>,
    /// ACP session id that emitted this cursor.
    pub acp_session_id: Option<String>,
    pub head_commit: Option<String>,
    pub tree_sha: Option<String>,
    pub ref_name: Option<String>,
    pub created_at: i64,
}

/// A pre-turn git tree snapshot captured right before a prompt began executing.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnCheckpoint {
    pub session_id: String,
    pub prompt_seq: i64,
    pub cutoff_seq: i64,
    pub head_commit: Option<String>,
    pub tree_sha: Option<String>,
    pub ref_name: Option<String>,
    pub created_at: i64,
}
