//! SQLite storage. The `events` table is the source of truth and is
//! append-only (enforced by triggers); everything else is derived or config.
//!
//! Secrets never go here: see [`crate::secrets`].


mod automations;
mod connectors;
mod devices;
mod events;
mod memory;
mod message_pins;
mod notes;
mod review_pins;
mod schema;
mod sessions;
mod workspaces;

pub use automations::AutomationRow;
pub use connectors::{ConnectorRow, RawTool};
pub use devices::{caps_to_json, DeviceRecord, PushRow};
pub use events::{GatewayRequestRow, PromptAppend, StatEvent, StatWhat};
#[cfg(test)]
pub(crate) use events::parse_usage;
pub use memory::{MemoryPageOp, MemoryStoreError};
pub use sessions::{SessionCheckpoint, TurnCheckpoint};
pub use workspaces::SkillRow;

use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use crate::util::now_ms;

use self::schema::{ADDED_COLUMNS, SCHEMA};

pub struct Store {
    conn: Mutex<Connection>,
}

pub(super) fn enum_str<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v).expect("enum serializes") {
        Value::String(s) => s,
        other => other.to_string(),
    }
}

pub(super) fn enum_parse<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_value(Value::String(s.to_string())).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub(super) fn json_parse<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        // Owner-only, like the rest of the data directory.
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        for (table, column, ty) in ADDED_COLUMNS {
            let has: bool = conn.query_row(
                "SELECT COUNT(*) > 0 FROM pragma_table_info(?1) WHERE name = ?2",
                params![table, column],
                |r| r.get(0),
            )?;
            if !has {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ty}"))?;
            }
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub(super) fn db(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ---- host ----

    /// Return the host id, creating the host row on first start.
    pub fn ensure_host(&self, os: &str, version: &str) -> Result<String> {
        let db = self.db();
        if let Some(id) = db
            .query_row("SELECT host_id FROM host WHERE id = 1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            db.execute(
                "UPDATE host SET os = ?1, version = ?2 WHERE id = 1",
                params![os, version],
            )?;
            return Ok(id);
        }
        let id = crate::util::new_id("host");
        db.execute(
            "INSERT INTO host (id, host_id, os, version, created_at) VALUES (1, ?1, ?2, ?3, ?4)",
            params![id, os, version, now_ms()],
        )?;
        Ok(id)
    }

    pub fn host_get(&self, field: &str) -> Result<Option<String>> {
        let col = match field {
            "public_key" => "public_key",
            "secret_backend" => "secret_backend",
            _ => return Err(anyhow!("unknown host field {field}")),
        };
        Ok(self
            .db()
            .query_row(&format!("SELECT {col} FROM host WHERE id = 1"), [], |r| {
                r.get(0)
            })
            .optional()?
            .flatten())
    }

    pub fn host_set(&self, field: &str, value: &str) -> Result<()> {
        let col = match field {
            "public_key" => "public_key",
            "secret_backend" => "secret_backend",
            _ => return Err(anyhow!("unknown host field {field}")),
        };
        self.db().execute(
            &format!("UPDATE host SET {col} = ?1 WHERE id = 1"),
            params![value],
        )?;
        Ok(())
    }

    // ---- settings ----

    pub fn setting_get<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let v: Option<String> = self
            .db()
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0))
            .optional()?;
        Ok(match v {
            Some(s) => Some(serde_json::from_str(&s)?),
            None => None,
        })
    }

    pub fn setting_set<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.db().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn setting_delete(&self, key: &str) -> Result<()> {
        self.db()
            .execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::title::TitleSource;
    use agenthost_proto::*;
    use serde_json::json;

    fn setup() -> (Store, String) {
        let st = Store::open_in_memory().unwrap();
        st.ensure_host("linux", "0").unwrap();
        let w = Workspace {
            workspace_id: "ws_1".into(),
            name: "w".into(),
            path: "/tmp/w".into(),
            kind: WorkspaceKind::Folder,
            network: NetworkProfile::default(),
            connectors: vec![],
            skills: Default::default(),
            memory: Default::default(),
            created_at: 0,
            default_agent: None,
            default_profile_id: None,
        };
        st.workspace_insert(&w).unwrap();
        let s = Session {
            session_id: "ses_1".into(),
            workspace_id: "ws_1".into(),
            agent: AgentKind::Fake,
            profile_id: None,
            archived_at: None,
            worktree: None,
            config_options: vec![],
            side_questions: false,
            commands: vec![],
            pull_request: None,
            pinned_at: None,
            queue_paused: false,
            allowed_hosts: vec![],
            forked_from: None,
            approval_mode: Default::default(),
            automation_id: None,
            state: SessionState::Created,
            state_reason: None,
            acp_session_id: None,
            title: None,
            created_at: 0,
            updated_at: 0,
            last_seq: 0,
        };
        st.session_insert(&s).unwrap();
        (st, "ses_1".into())
    }

    #[test]
    fn old_databases_gain_the_profile_column() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        {
            // A sessions table from before agent profiles.
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE sessions (session_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, agent TEXT NOT NULL, state TEXT NOT NULL, state_reason TEXT, acp_session_id TEXT, title TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_seq INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO sessions VALUES ('ses_old', 'ws_1', 'claude', 'ended', NULL, NULL, NULL, 1, 2, 0);",
            )
            .unwrap();
        }
        let st = Store::open(&path).unwrap();
        let s = st.session_get("ses_old").unwrap().unwrap();
        assert_eq!((s.agent, s.profile_id), (AgentKind::Claude, None));
        // And opening again is a no-op.
        drop(st);
        Store::open(&path).unwrap();
    }

    #[test]
    fn a_session_keeps_its_pull_request() {
        let (st, sid) = setup();
        assert_eq!(st.session_get(&sid).unwrap().unwrap().pull_request, None);
        let mut pr = SessionPullRequest { number: 48483, url: "https://github.com/o/r/pull/48483".into(), state: None };
        assert!(st.session_set_pull_request(&sid, &pr).unwrap());
        assert_eq!(st.session_get(&sid).unwrap().unwrap().pull_request, Some(pr.clone()));
        assert!(!st.session_set_pull_request("ses_none", &SessionPullRequest { number: 1, url: "u".into(), state: None }).unwrap());
        // Its state, only while it is still the session's pull request.
        assert!(st.session_set_pull_request_state(&sid, &pr.url, PullRequestState::Merged).unwrap());
        pr.state = Some(PullRequestState::Merged);
        assert_eq!(st.session_get(&sid).unwrap().unwrap().pull_request, Some(pr));
        assert!(!st.session_set_pull_request_state(&sid, "https://github.com/o/r/pull/1", PullRequestState::Closed).unwrap());
    }

    #[test]
    fn a_session_can_be_pinned_and_unpinned() {
        let (st, sid) = setup();
        assert_eq!(st.session_get(&sid).unwrap().unwrap().pinned_at, None);
        assert!(st.session_set_pinned(&sid, Some(1234)).unwrap());
        assert_eq!(st.session_get(&sid).unwrap().unwrap().pinned_at, Some(1234));
        assert_eq!(st.session_list(None).unwrap()[0].pinned_at, Some(1234), "the list carries it too");
        assert!(st.session_set_pinned(&sid, None).unwrap());
        assert_eq!(st.session_get(&sid).unwrap().unwrap().pinned_at, None);
        assert!(!st.session_set_pinned("ses_none", Some(1)).unwrap());
    }

    #[test]
    fn the_users_title_beats_the_hosts_and_better_sources_win() {
        let (st, sid) = setup();
        let title = |st: &Store| st.session_get(&sid).unwrap().unwrap().title;
        assert!(st.session_wants_title(&sid).unwrap());
        assert!(st.session_set_auto_title(&sid, "Fix the bug", TitleSource::Prompt).unwrap());
        assert_eq!(title(&st).as_deref(), Some("Fix the bug"));
        assert!(st.session_wants_title(&sid).unwrap(), "a first message is not a good title");
        assert!(!st.session_set_auto_title(&sid, "Second message", TitleSource::Prompt).unwrap(), "only the first");
        assert!(st.session_set_auto_title(&sid, "Flaky resume test", TitleSource::Asked).unwrap());
        assert!(!st.session_wants_title(&sid).unwrap());
        assert!(!st.session_set_auto_title(&sid, "Later message", TitleSource::Prompt).unwrap());
        assert!(st.session_set_auto_title(&sid, "Agent's name", TitleSource::Agent).unwrap());
        assert!(!st.session_set_auto_title(&sid, "Asked again", TitleSource::Asked).unwrap());
        assert!(st.session_set_auto_title(&sid, "Agent renamed it", TitleSource::Agent).unwrap());
        assert_eq!(title(&st).as_deref(), Some("Agent renamed it"));
        // The user's title shows over it, and clearing it brings it back.
        st.session_set_title(&sid, Some("Mine")).unwrap();
        assert_eq!(title(&st).as_deref(), Some("Mine"));
        assert!(!st.session_set_auto_title(&sid, "Agent again", TitleSource::Agent).unwrap(), "not shown");
        assert_eq!(title(&st).as_deref(), Some("Mine"));
        st.session_set_title(&sid, None).unwrap();
        assert_eq!(title(&st).as_deref(), Some("Agent again"));
        assert_eq!(st.session_list(None).unwrap()[0].title.as_deref(), Some("Agent again"));
    }

    #[test]
    fn older_sessions_are_titled_from_their_first_message() {
        let (st, sid) = setup();
        assert_eq!(st.backfill_prompt_titles().unwrap(), 0, "no messages yet");
        st.append_prompt(&sid, "p1", json!({"text": "make the tests pass. then push"}), 20).unwrap();
        st.append_prompt(&sid, "p2", json!({"text": "and the docs"}), 20).unwrap();
        assert_eq!(st.first_prompt_text(&sid).unwrap().as_deref(), Some("make the tests pass. then push"));
        assert_eq!(st.backfill_prompt_titles().unwrap(), 1);
        assert_eq!(st.session_get(&sid).unwrap().unwrap().title.as_deref(), Some("Make the tests pass"));
        assert_eq!(st.backfill_prompt_titles().unwrap(), 0, "once");
    }

    #[test]
    fn session_had_injected_context_tracks_active_agent_turns() {
        let (st, sid) = setup();
        assert!(!st.session_had_injected_context(&sid).unwrap());

        st.set_state(&sid, SessionState::Starting, None, None).unwrap();
        let (_, idle_ev) = st.set_state(&sid, SessionState::Idle, None, None).unwrap();
        st.set_state(
            &sid,
            SessionState::Running,
            None,
            Some(json!({"prompt_seq": 1, "memory": {"brief": true, "topics": 2}})),
        )
        .unwrap();
        assert!(st.session_had_injected_context(&sid).unwrap());

        // Rewinding past the turn that received memory clears it.
        st.append_event(
            &sid,
            EventType::SessionRewound,
            json!({"cutoff_seq": idle_ev.seq}),
        )
        .unwrap();
        assert!(!st.session_had_injected_context(&sid).unwrap());

        // A handoff brief injected on the new agent's turn marks context injected,
        // and a later agent handoff seam resets it for the next agent until its turn runs.
        st.set_state(&sid, SessionState::Idle, None, None).unwrap();
        st.set_state(
            &sid,
            SessionState::Running,
            None,
            Some(json!({"prompt_seq": 2, "handoff_brief": true})),
        )
        .unwrap();
        assert!(st.session_had_injected_context(&sid).unwrap());

        st.append_event(
            &sid,
            EventType::AgentChanged,
            json!({"from": {"agent": "claude"}, "to": {"agent": "antigravity"}}),
        )
        .unwrap();
        assert!(!st.session_had_injected_context(&sid).unwrap());
    }

    #[test]
    fn events_are_ordered_and_append_only() {
        let (st, sid) = setup();
        let a = st
            .append_event(&sid, EventType::AgentMessage, json!({"text":"a"}))
            .unwrap();
        let b = st
            .append_event(&sid, EventType::AgentMessage, json!({"text":"b"}))
            .unwrap();
        assert_eq!((a.seq, b.seq), (1, 2));
        let all = st.events_after(&sid, 0, 100).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(st.events_count_after(&sid, 0).unwrap(), 2);
        assert_eq!(st.events_count_after(&sid, 1).unwrap(), 1);
        assert_eq!(st.events_count_after(&sid, 2).unwrap(), 0);
        assert_eq!(
            st.events_after(&sid, 1, 100).unwrap()[0].payload["text"],
            "b"
        );
        let db = st.db();
        assert!(db.execute("UPDATE events SET payload = '{}'", []).is_err());
        assert!(db.execute("DELETE FROM events", []).is_err());
    }

    #[test]
    fn state_transitions_are_checked_and_logged() {
        let (st, sid) = setup();
        assert!(st
            .set_state(&sid, SessionState::Running, None, None)
            .is_err());
        st.set_state(&sid, SessionState::Starting, None, None)
            .unwrap();
        let (s, ev) = st
            .set_state(&sid, SessionState::Failed, Some("boom"), None)
            .unwrap();
        assert_eq!(s.state, SessionState::Failed);
        assert_eq!(ev.payload["reason"], "boom");
        assert!(st.set_state(&sid, SessionState::Idle, None, None).is_err());
    }

    #[test]
    fn prompts_are_idempotent() {
        let (st, sid) = setup();
        let PromptAppend::New(e1) = st.append_prompt(&sid, "p1", json!({"text":"hi"}), 20).unwrap() else { panic!("not recorded") };
        let PromptAppend::Known(s2) = st.append_prompt(&sid, "p1", json!({"text":"hi"}), 20).unwrap() else { panic!("recorded twice") };
        assert_eq!(e1.seq, s2);
        assert_eq!(st.events_after(&sid, 0, 10).unwrap().len(), 1);
    }

    #[test]
    fn waiting_prompts_are_kept_until_started_or_dropped() {
        let (st, sid) = setup();
        let seq = |r: PromptAppend| match r {
            PromptAppend::New(e) => e.seq,
            other => panic!("{other:?}"),
        };
        let a = seq(st.append_prompt(&sid, "a", json!({"text":"a"}), 3).unwrap());
        let b = seq(st.append_prompt(&sid, "b", json!({"text":"b"}), 3).unwrap());
        let c = seq(st.append_prompt(&sid, "c", json!({"text":"c"}), 3).unwrap());
        assert!(matches!(st.append_prompt(&sid, "d", json!({"text":"d"}), 3).unwrap(), PromptAppend::Full));
        // A prompt id seen before is known even when no more may wait.
        assert!(matches!(st.append_prompt(&sid, "a", json!({"text":"a"}), 3).unwrap(), PromptAppend::Known(s) if s == a));
        let waiting = |st: &Store| st.queued_prompts(&sid).unwrap().iter().map(|e| e.seq).collect::<Vec<_>>();
        assert_eq!(waiting(&st), vec![a, b, c]);

        // Its turn beginning takes a prompt off the list, with the state change.
        st.set_state(&sid, SessionState::Starting, None, None).unwrap();
        st.set_state(&sid, SessionState::Idle, None, None).unwrap();
        st.set_state(&sid, SessionState::Running, None, Some(json!({"prompt_seq": a}))).unwrap();
        assert_eq!(waiting(&st), vec![b, c]);

        // Dropping says so in the log, once.
        let dropped = st.drop_prompts(&sid, &[a, b], "stopped").unwrap();
        assert_eq!(dropped.len(), 1, "a had started");
        assert_eq!(dropped[0].kind, EventType::PromptDropped);
        assert_eq!(dropped[0].payload, json!({"prompt_seq": b, "prompt_id": "b", "reason": "stopped"}));
        assert!(st.drop_prompts(&sid, &[b], "stopped").unwrap().is_empty());
        assert_eq!(waiting(&st), vec![c]);
        seq(st.append_prompt(&sid, "d", json!({"text":"d"}), 3).unwrap());

        assert!(!st.session_get(&sid).unwrap().unwrap().queue_paused);
        assert!(st.session_set_queue_paused(&sid, true).unwrap());
        assert!(!st.session_set_queue_paused(&sid, true).unwrap(), "no change");
        assert!(st.session_get(&sid).unwrap().unwrap().queue_paused);
    }
    #[test]
    fn stat_events_read_turns_and_approvals_from_the_log() {
        let (st, sid) = setup();
        st.set_state(&sid, SessionState::Starting, None, None).unwrap();
        st.set_state(&sid, SessionState::Idle, None, None).unwrap();
        st.append_event(&sid, EventType::Prompt, json!({"text": "hi", "device": "local"})).unwrap();
        st.set_state(&sid, SessionState::Running, None, Some(json!({"prompt_seq": 3}))).unwrap();
        st.append_event(&sid, EventType::ToolCall, json!({"tool_call_id": "tc_1", "name": "read", "source": "sandbox"})).unwrap();
        st.append_event(
            &sid,
            EventType::ApprovalRequested,
            json!({"approval_id": "ap_1", "session_id": sid, "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
                "tool": "run_command", "arguments": {"argv": ["cargo", "test", "-p", "x"], "allow_rule": ["cargo", "test"]}}),
        )
        .unwrap();
        st.append_event(&sid, EventType::ApprovalResolved, json!({"approval_id": "ap_1", "decision": ApprovalDecision::Approve, "timed_out": false, "device": "d"})).unwrap();
        st.append_event(&sid, EventType::ApprovalRequested, json!({"approval_id": "ap_2", "connector_id": "con_1", "connector_name": "nano", "tool": "write_html", "arguments": {}})).unwrap();
        st.append_event(&sid, EventType::ApprovalResolved, json!({"approval_id": "ap_2", "decision": ApprovalDecision::Deny, "device": "", "withdrawn": true})).unwrap();
        st.append_event(&sid, EventType::ApprovalRequested, json!({"approval_id": "ap_3", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS", "tool": "git_push", "arguments": {}})).unwrap();
        st.append_event(&sid, EventType::ApprovalResolved, json!({"approval_id": "ap_3", "decision": ApprovalDecision::Deny, "timed_out": false, "device": "session ended"})).unwrap();
        st.append_event(&sid, EventType::TurnEnd, json!({"stop_reason": "end_turn", "prompt_seq": 3, "usage": {"inputTokens": 1000, "cachedReadTokens": 800, "outputTokens": 200, "totalTokens": 1200}})).unwrap();
        let what: Vec<StatWhat> = st.stat_events(None).unwrap().into_iter().map(|e| e.what).collect();
        assert_eq!(
            what,
            vec![
                StatWhat::Prompt { remote: false },
                StatWhat::TurnBegan(3),
                StatWhat::ToolCall,
                StatWhat::Asked { approval_id: "ap_1".into(), connector: "AgentOS".into(), builtin: true, tool: "run_command".into(), command: vec!["cargo".into(), "test".into()] },
                StatWhat::Answered { approval_id: "ap_1".into(), approved: true, by_person: true, remote: true },
                StatWhat::Asked { approval_id: "ap_2".into(), connector: "nano".into(), builtin: false, tool: "write_html".into(), command: vec![] },
                StatWhat::Answered { approval_id: "ap_2".into(), approved: false, by_person: false, remote: false },
                StatWhat::Asked { approval_id: "ap_3".into(), connector: "AgentOS".into(), builtin: true, tool: "git_push".into(), command: vec![] },
                StatWhat::Answered { approval_id: "ap_3".into(), approved: false, by_person: false, remote: false },
                StatWhat::TurnEnded { seq: 3, tokens: TokenStats { input: 200, cached: 800, output: 200 } },
            ]
        );
        assert!(st.stat_events(Some(i64::MAX)).unwrap().is_empty());
    }

}
