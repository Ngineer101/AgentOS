//! Spatial review pins anchored to workspace files and line ranges.

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};

use crate::util::now_ms;

use super::Store;

const PIN_COLS: &str =
    "pin_id, session_id, path, start_line, end_line, snippet, note, status, applied_seq, created_at, updated_at";

fn row_pin(r: &Row) -> rusqlite::Result<ReviewPin> {
    let status_raw: String = r.get(7)?;
    let status = ReviewPinStatus::parse(&status_raw).unwrap_or(ReviewPinStatus::Queued);
    Ok(ReviewPin {
        pin_id: r.get(0)?,
        session_id: r.get(1)?,
        path: r.get(2)?,
        start_line: r.get::<_, i64>(3)?.max(0) as u32,
        end_line: r.get::<_, i64>(4)?.max(0) as u32,
        snippet: r.get(5)?,
        note: r.get(6)?,
        status,
        applied_seq: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

impl Store {
    pub fn review_pin_insert(&self, pin: &ReviewPin) -> Result<()> {
        self.db().execute(
            &format!(
                "INSERT INTO review_pins ({PIN_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
            ),
            params![
                pin.pin_id,
                pin.session_id,
                pin.path,
                pin.start_line as i64,
                pin.end_line as i64,
                pin.snippet,
                pin.note,
                pin.status.as_str(),
                pin.applied_seq,
                pin.created_at,
                pin.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn review_pin_get(&self, pin_id: &str) -> Result<Option<ReviewPin>> {
        self.db()
            .query_row(
                &format!("SELECT {PIN_COLS} FROM review_pins WHERE pin_id = ?1"),
                params![pin_id],
                row_pin,
            )
            .optional()
            .map_err(Into::into)
    }

    /// All pins for one session: queued first, then applying, then applied,
    /// ordered by file/line then creation time.
    pub fn review_pin_list(&self, session_id: &str) -> Result<Vec<ReviewPin>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {PIN_COLS} FROM review_pins
             WHERE session_id = ?1
             ORDER BY CASE status WHEN 'queued' THEN 0 WHEN 'applying' THEN 1 ELSE 2 END,
                      created_at ASC, rowid ASC"
        ))?;
        let rows = st
            .query_map(params![session_id], row_pin)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn review_pin_count(&self, session_id: &str) -> Result<usize> {
        let n: i64 = self.db().query_row(
            "SELECT COUNT(*) FROM review_pins WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }

    pub fn review_pin_update(
        &self,
        pin_id: &str,
        note: &str,
        start_line: Option<u32>,
        end_line: Option<u32>,
    ) -> Result<Option<ReviewPin>> {
        let Some(mut pin) = self.review_pin_get(pin_id)? else {
            return Ok(None);
        };
        if pin.status != ReviewPinStatus::Queued {
            anyhow::bail!("only queued pins can be edited");
        }
        pin.note = note.to_string();
        if let Some(s) = start_line {
            pin.start_line = s;
        }
        if let Some(e) = end_line {
            pin.end_line = e;
        }
        if pin.end_line < pin.start_line {
            pin.end_line = pin.start_line;
        }
        pin.updated_at = now_ms();
        self.db().execute(
            "UPDATE review_pins SET note = ?2, start_line = ?3, end_line = ?4, updated_at = ?5 WHERE pin_id = ?1",
            params![
                pin.pin_id,
                pin.note,
                pin.start_line as i64,
                pin.end_line as i64,
                pin.updated_at,
            ],
        )?;
        Ok(Some(pin))
    }

    pub fn review_pin_remove(&self, pin_id: &str) -> Result<Option<ReviewPin>> {
        let Some(pin) = self.review_pin_get(pin_id)? else {
            return Ok(None);
        };
        self.db()
            .execute("DELETE FROM review_pins WHERE pin_id = ?1", params![pin_id])?;
        Ok(Some(pin))
    }

    /// Mark the specified queued pins as `applying` for `prompt_seq`, returning
    /// the updated rows in order.
    pub fn review_pin_mark_applying(
        &self,
        session_id: &str,
        pin_ids: &[String],
        prompt_seq: i64,
    ) -> Result<Vec<ReviewPin>> {
        let now = now_ms();
        let db = self.db();
        let mut updated = Vec::new();
        for id in pin_ids {
            let changed = db.execute(
                "UPDATE review_pins SET status = 'applying', applied_seq = ?3, updated_at = ?4
                 WHERE pin_id = ?1 AND session_id = ?2 AND status = 'queued'",
                params![id, session_id, prompt_seq, now],
            )?;
            if changed > 0 {
                if let Some(pin) = db
                    .query_row(
                        &format!("SELECT {PIN_COLS} FROM review_pins WHERE pin_id = ?1"),
                        params![id],
                        row_pin,
                    )
                    .optional()?
                {
                    updated.push(pin);
                }
            }
        }
        Ok(updated)
    }

    /// Transition any `applying` pins for `session_id` to `applied` once a turn ends.
    pub fn review_pin_complete_applying(&self, session_id: &str) -> Result<Vec<ReviewPin>> {
        let now = now_ms();
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {PIN_COLS} FROM review_pins WHERE session_id = ?1 AND status = 'applying'"
        ))?;
        let mut rows = st
            .query_map(params![session_id], row_pin)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(st);
        if rows.is_empty() {
            return Ok(rows);
        }
        db.execute(
            "UPDATE review_pins SET status = 'applied', updated_at = ?2
             WHERE session_id = ?1 AND status = 'applying'",
            params![session_id, now],
        )?;
        for p in &mut rows {
            p.status = ReviewPinStatus::Applied;
            p.updated_at = now;
        }
        Ok(rows)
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
            title: Some("Sync".into()),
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
    fn pin_lifecycle_queued_applying_applied() {
        let (store, sid) = setup_session();
        let pin = ReviewPin {
            pin_id: "pin_1".into(),
            session_id: sid.clone(),
            path: "ios/Sync/EventStore.swift".into(),
            start_line: 42,
            end_line: 44,
            snippet: Some("+ replaceEvents".into()),
            note: "Append deltas instead".into(),
            status: ReviewPinStatus::Queued,
            applied_seq: None,
            created_at: 100,
            updated_at: 100,
        };
        store.review_pin_insert(&pin).unwrap();
        assert_eq!(store.review_pin_list(&sid).unwrap().len(), 1);

        let edited = store
            .review_pin_update("pin_1", "Append delta beyond lastSeq", Some(42), Some(45))
            .unwrap()
            .unwrap();
        assert_eq!(edited.end_line, 45);
        assert_eq!(edited.note, "Append delta beyond lastSeq");

        let applying = store
            .review_pin_mark_applying(&sid, &["pin_1".into()], 17)
            .unwrap();
        assert_eq!(applying.len(), 1);
        assert_eq!(applying[0].status, ReviewPinStatus::Applying);
        assert_eq!(applying[0].applied_seq, Some(17));
        assert!(store
            .review_pin_update("pin_1", "too late", None, None)
            .is_err());

        let done = store.review_pin_complete_applying(&sid).unwrap();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].status, ReviewPinStatus::Applied);
    }
}
