//! Session message and section/block pins (`message_pin.*`, protocol 39).

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};

use crate::util::now_ms;

use super::Store;

const MPIN_COLS: &str =
    "pin_id, session_id, event_seq, block_anchor, kind, title, excerpt, created_at, updated_at";

fn row_message_pin(r: &Row) -> rusqlite::Result<MessagePin> {
    let anchor_raw: String = r.get(3)?;
    let kind_raw: String = r.get(4)?;
    Ok(MessagePin {
        pin_id: r.get(0)?,
        session_id: r.get(1)?,
        event_seq: r.get(2)?,
        block_anchor: (!anchor_raw.is_empty()).then_some(anchor_raw),
        kind: MessagePinKind::parse(&kind_raw).unwrap_or(MessagePinKind::Reply),
        title: r.get(5)?,
        excerpt: r.get(6)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

impl Store {
    pub fn message_pin_get(&self, pin_id: &str) -> Result<Option<MessagePin>> {
        self.db()
            .query_row(
                &format!("SELECT {MPIN_COLS} FROM message_pins WHERE pin_id = ?1"),
                params![pin_id],
                row_message_pin,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn message_pin_find(
        &self,
        session_id: &str,
        event_seq: i64,
        block_anchor: Option<&str>,
    ) -> Result<Option<MessagePin>> {
        let anchor = block_anchor.unwrap_or("");
        self.db()
            .query_row(
                &format!(
                    "SELECT {MPIN_COLS} FROM message_pins
                     WHERE session_id = ?1 AND event_seq = ?2 AND block_anchor = ?3"
                ),
                params![session_id, event_seq, anchor],
                row_message_pin,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Insert a new message/section pin, or update an existing pin at the same
    /// `(session_id, event_seq, block_anchor)` and return the resulting row.
    pub fn message_pin_upsert(&self, pin: &MessagePin) -> Result<MessagePin> {
        let anchor = pin.block_anchor.as_deref().unwrap_or("");
        if let Some(mut existing) =
            self.message_pin_find(&pin.session_id, pin.event_seq, pin.block_anchor.as_deref())?
        {
            existing.kind = pin.kind;
            existing.title = pin.title.clone();
            existing.excerpt = pin.excerpt.clone();
            existing.updated_at = pin.updated_at;
            self.db().execute(
                "UPDATE message_pins SET kind = ?2, title = ?3, excerpt = ?4, updated_at = ?5
                 WHERE pin_id = ?1",
                params![
                    existing.pin_id,
                    existing.kind.as_str(),
                    existing.title,
                    existing.excerpt,
                    existing.updated_at,
                ],
            )?;
            return Ok(existing);
        }
        self.db().execute(
            &format!(
                "INSERT INTO message_pins ({MPIN_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
            ),
            params![
                pin.pin_id,
                pin.session_id,
                pin.event_seq,
                anchor,
                pin.kind.as_str(),
                pin.title,
                pin.excerpt,
                pin.created_at,
                pin.updated_at,
            ],
        )?;
        Ok(pin.clone())
    }

    /// All message/section pins for one session, newest pinned first.
    pub fn message_pin_list(&self, session_id: &str) -> Result<Vec<MessagePin>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {MPIN_COLS} FROM message_pins
             WHERE session_id = ?1
             ORDER BY created_at DESC, rowid DESC"
        ))?;
        let rows = st
            .query_map(params![session_id], row_message_pin)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn message_pin_count(&self, session_id: &str) -> Result<usize> {
        let n: i64 = self.db().query_row(
            "SELECT COUNT(*) FROM message_pins WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    pub fn message_pin_update(&self, pin_id: &str, title: &str) -> Result<Option<MessagePin>> {
        let Some(mut pin) = self.message_pin_get(pin_id)? else {
            return Ok(None);
        };
        pin.title = title.to_string();
        pin.updated_at = now_ms();
        self.db().execute(
            "UPDATE message_pins SET title = ?2, updated_at = ?3 WHERE pin_id = ?1",
            params![pin.pin_id, pin.title, pin.updated_at],
        )?;
        Ok(Some(pin))
    }

    pub fn message_pin_remove(&self, pin_id: &str) -> Result<Option<MessagePin>> {
        let Some(pin) = self.message_pin_get(pin_id)? else {
            return Ok(None);
        };
        self.db()
            .execute("DELETE FROM message_pins WHERE pin_id = ?1", params![pin_id])?;
        Ok(Some(pin))
    }

    /// Remove pins anchored to events superseded by an in-place prompt edit rewind.
    pub fn message_pin_prune_rewound(
        &self,
        session_id: &str,
        cutoff_seq: i64,
        replaced_prompt_seq: i64,
    ) -> Result<Vec<MessagePin>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {MPIN_COLS} FROM message_pins
             WHERE session_id = ?1 AND (event_seq > ?2 OR event_seq = ?3)"
        ))?;
        let removed = st
            .query_map(params![session_id, cutoff_seq, replaced_prompt_seq], row_message_pin)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(st);
        if !removed.is_empty() {
            db.execute(
                "DELETE FROM message_pins
                 WHERE session_id = ?1 AND (event_seq > ?2 OR event_seq = ?3)",
                params![session_id, cutoff_seq, replaced_prompt_seq],
            )?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_session() -> (Store, String) {
        let store = Store::open_in_memory().unwrap();
        let ws = Workspace {
            workspace_id: "ws_1".into(),
            name: "Repo".into(),
            path: "/tmp/repo".into(),
            kind: WorkspaceKind::Repo,
            network: NetworkProfile::default(),
            connectors: vec![],
            skills: Default::default(),
            memory: Default::default(),
            created_at: 1,
            default_agent: None,
            default_profile_id: None,
        };
        store.workspace_ensure(&ws).unwrap();
        let ses = Session {
            session_id: "ses_1".into(),
            workspace_id: "ws_1".into(),
            agent: AgentKind::Claude,
            profile_id: None,
            state: SessionState::Idle,
            state_reason: None,
            acp_session_id: None,
            title: Some("Deploy".into()),
            created_at: 1,
            updated_at: 1,
            last_seq: 0,
            archived_at: None,
            pinned_at: None,
            worktree: None,
            config_options: vec![],
            side_questions: false,
            pull_request: None,
            automation_id: None,
            queue_paused: false,
            commands: vec![],
            approval_mode: ApprovalMode::Ask,
            allowed_hosts: vec![],
            forked_from: None,
        };
        store.session_insert(&ses).unwrap();
        (store, "ses_1".into())
    }

    #[test]
    fn message_pin_crud_upsert_and_prune() {
        let (store, sid) = setup_session();
        let whole = MessagePin {
            pin_id: "mpin_1".into(),
            session_id: sid.clone(),
            event_seq: 4,
            block_anchor: None,
            kind: MessagePinKind::Reply,
            title: "Release steps".into(),
            excerpt: "1. Build\n2. Ship".into(),
            created_at: 100,
            updated_at: 100,
        };
        let saved = store.message_pin_upsert(&whole).unwrap();
        assert_eq!(saved.pin_id, "mpin_1");

        // Same message + different section anchor coexists cleanly.
        let sec = MessagePin {
            pin_id: "mpin_2".into(),
            session_id: sid.clone(),
            event_seq: 4,
            block_anchor: Some("section:0".into()),
            kind: MessagePinKind::Section,
            title: "Deploy checklist".into(),
            excerpt: "## Deploy checklist\n- [ ] Tag release".into(),
            created_at: 200,
            updated_at: 200,
        };
        store.message_pin_upsert(&sec).unwrap();
        assert_eq!(store.message_pin_list(&sid).unwrap().len(), 2);

        // Upserting the same anchor updates in place rather than duplicating.
        let mut dup = sec.clone();
        dup.pin_id = "mpin_other".into();
        dup.title = "Updated checklist".into();
        dup.updated_at = 250;
        let updated = store.message_pin_upsert(&dup).unwrap();
        assert_eq!(updated.pin_id, "mpin_2");
        assert_eq!(updated.title, "Updated checklist");
        assert_eq!(store.message_pin_count(&sid).unwrap(), 2);

        // Rename works.
        let renamed = store.message_pin_update("mpin_1", "Final steps").unwrap().unwrap();
        assert_eq!(renamed.title, "Final steps");

        // Rewind prunes pins past cutoff or on replaced prompt.
        let later = MessagePin {
            pin_id: "mpin_3".into(),
            session_id: sid.clone(),
            event_seq: 9,
            block_anchor: None,
            kind: MessagePinKind::Prompt,
            title: "Follow-up".into(),
            excerpt: "Try again".into(),
            created_at: 300,
            updated_at: 300,
        };
        store.message_pin_upsert(&later).unwrap();
        let pruned = store.message_pin_prune_rewound(&sid, 5, 4).unwrap();
        assert_eq!(pruned.len(), 3);
        assert!(store.message_pin_list(&sid).unwrap().is_empty());
    }
}
