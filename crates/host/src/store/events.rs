//! Append-only session event log, prompt queue, state transitions, and stats queries.

use agenthost_proto::*;
use anyhow::{anyhow, Result};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::Value;

use crate::util::now_ms;

use super::sessions::{row_session, SESSION_SELECT};
use super::{enum_parse, enum_str, json_parse, Store};

/// One thing in the log that `stats.get` counts.
#[derive(Debug, Clone, PartialEq)]
pub struct StatEvent {
    pub session_id: String,
    pub ts: i64,
    pub what: StatWhat,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatWhat {
    /// The agent started on the message with this sequence number.
    TurnBegan(i64),
    /// Its turn for that message finished.
    TurnEnded(i64),
    Asked {
        approval_id: String,
        connector: String,
        /// One of the host's own tools.
        builtin: bool,
        tool: String,
        /// `run_command` only: the prefix it offered to always allow, else
        /// the command's first two words.
        command: Vec<String>,
    },
    Answered { approval_id: String, approved: bool, by_person: bool },
}

/// What [`Store::append_prompt`] did.
#[derive(Debug)]
pub enum PromptAppend {
    /// Recorded: its `prompt` event.
    New(Event),
    /// This prompt id was recorded before, at this seq.
    Known(i64),
    /// As many prompts as may wait are waiting.
    Full,
}

fn row_event(r: &Row) -> rusqlite::Result<Event> {
    Ok(Event {
        session_id: r.get(0)?,
        seq: r.get(1)?,
        kind: enum_parse(&r.get::<_, String>(2)?)?,
        payload: json_parse(&r.get::<_, String>(3)?)?,
        ts: r.get(4)?,
    })
}

fn append_in_tx(
    tx: &rusqlite::Transaction,
    session_id: &str,
    kind: EventType,
    payload: Value,
) -> Result<Event> {
    let last: i64 = tx
        .query_row(
            "SELECT last_seq FROM sessions WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| anyhow!("no session {session_id}"))?;
    let seq = last + 1;
    let ts = now_ms();
    tx.execute(
        "INSERT INTO events (session_id, seq, type, payload, ts) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, seq, kind.as_str(), payload.to_string(), ts],
    )?;
    tx.execute(
        "UPDATE sessions SET last_seq = ?2, updated_at = ?3 WHERE session_id = ?1",
        params![session_id, seq, ts],
    )?;
    Ok(Event {
        session_id: session_id.to_string(),
        seq,
        kind,
        payload,
        ts,
    })
}

impl Store {
    /// Append one event, assigning the next `seq`. Returns the stored event.
    pub fn append_event(&self, session_id: &str, kind: EventType, payload: Value) -> Result<Event> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let ev = append_in_tx(&tx, session_id, kind, payload)?;
        tx.commit()?;
        Ok(ev)
    }

    /// Change a session's state and record it as a `session.state` event,
    /// atomically. Refuses transitions the state machine does not allow.
    pub fn set_state(
        &self,
        session_id: &str,
        state: SessionState,
        reason: Option<&str>,
        extra: Option<Value>,
    ) -> Result<(Session, Event)> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let current: String = tx
            .query_row(
                "SELECT state FROM sessions WHERE session_id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| anyhow!("no session {session_id}"))?;
        let current: SessionState =
            SessionState::parse(&current).ok_or_else(|| anyhow!("bad state {current}"))?;
        if !current.can_transition_to(state) {
            return Err(anyhow!("invalid transition {current} -> {state}"));
        }
        tx.execute(
            "UPDATE sessions SET state = ?2, state_reason = ?3 WHERE session_id = ?1",
            params![session_id, enum_str(&state), reason],
        )?;
        let mut payload = serde_json::json!({ "from": current, "state": state });
        if let Some(r) = reason {
            payload["reason"] = Value::String(r.to_string());
        }
        // The turn of a waiting prompt begins: with the state change, so the
        // log and the queue never disagree about it.
        if let (SessionState::Running, Some(seq)) = (state, extra.as_ref().and_then(|e| e["prompt_seq"].as_i64())) {
            tx.execute(
                "UPDATE prompt_ids SET status = 'started' WHERE session_id = ?1 AND seq = ?2 AND status = 'queued'",
                params![session_id, seq],
            )?;
        }
        if let Some(Value::Object(m)) = extra {
            for (k, v) in m {
                payload[k] = v;
            }
        }
        let ev = append_in_tx(&tx, session_id, EventType::SessionState, payload)?;
        let s = tx.query_row(
            &format!("SELECT {SESSION_SELECT} FROM sessions WHERE session_id = ?1"),
            params![session_id],
            row_session,
        )?;
        tx.commit()?;
        Ok((s, ev))
    }

    /// Record a prompt once per `prompt_id`. Returns the event and whether it is new.
    /// The seq of an already accepted prompt id.
    pub fn prompt_seq(&self, session_id: &str, prompt_id: &str) -> Result<Option<i64>> {
        Ok(self
            .db()
            .query_row(
                "SELECT seq FROM prompt_ids WHERE session_id = ?1 AND prompt_id = ?2",
                params![session_id, prompt_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?)
    }

    /// Record a prompt once per `prompt_id`, as waiting for the agent. No
    /// more than `max_queued` wait in a session.
    pub fn append_prompt(
        &self,
        session_id: &str,
        prompt_id: &str,
        payload: Value,
        max_queued: usize,
    ) -> Result<PromptAppend> {
        let mut db = self.db();
        let tx = db.transaction()?;
        if let Some(seq) = tx
            .query_row(
                "SELECT seq FROM prompt_ids WHERE session_id = ?1 AND prompt_id = ?2",
                params![session_id, prompt_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            return Ok(PromptAppend::Known(seq));
        }
        let queued: i64 = tx.query_row(
            "SELECT COUNT(*) FROM prompt_ids WHERE session_id = ?1 AND status = 'queued'",
            params![session_id],
            |r| r.get(0),
        )?;
        if queued as usize >= max_queued {
            return Ok(PromptAppend::Full);
        }
        let ev = append_in_tx(&tx, session_id, EventType::Prompt, payload)?;
        tx.execute(
            "INSERT INTO prompt_ids (session_id, prompt_id, seq, status) VALUES (?1, ?2, ?3, 'queued')",
            params![session_id, prompt_id, ev.seq],
        )?;
        tx.commit()?;
        Ok(PromptAppend::New(ev))
    }

    /// The prompts still waiting for the agent, oldest first.
    pub fn queued_prompts(&self, session_id: &str) -> Result<Vec<Event>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT e.session_id, e.seq, e.type, e.payload, e.ts FROM prompt_ids p JOIN events e ON e.session_id = p.session_id AND e.seq = p.seq WHERE p.session_id = ?1 AND p.status = 'queued' ORDER BY e.seq",
        )?;
        let rows = st
            .query_map(params![session_id], row_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Waiting prompts that will not be sent: each one still waiting is
    /// marked and gets a `prompt.dropped` event. Returns those events.
    pub fn drop_prompts(&self, session_id: &str, seqs: &[i64], reason: &str) -> Result<Vec<Event>> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let mut events = vec![];
        for seq in seqs {
            let prompt_id: Option<String> = tx
                .query_row(
                    "SELECT prompt_id FROM prompt_ids WHERE session_id = ?1 AND seq = ?2 AND status = 'queued'",
                    params![session_id, seq],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(prompt_id) = prompt_id else { continue };
            tx.execute(
                "UPDATE prompt_ids SET status = 'dropped' WHERE session_id = ?1 AND seq = ?2",
                params![session_id, seq],
            )?;
            events.push(append_in_tx(
                &tx,
                session_id,
                EventType::PromptDropped,
                serde_json::json!({"prompt_seq": seq, "prompt_id": prompt_id, "reason": reason}),
            )?);
        }
        tx.commit()?;
        Ok(events)
    }

    pub fn events_after(
        &self,
        session_id: &str,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<Event>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT session_id, seq, type, payload, ts FROM events WHERE session_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
        )?;
        let rows = st
            .query_map(params![session_id, after_seq, limit as i64], row_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// What `stats.get` counts from: when turns began and ended and when
    /// approvals were asked and answered, from `since` (ms) on, oldest first.
    pub fn stat_events(&self, since: Option<i64>) -> Result<Vec<StatEvent>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT session_id, type, ts, payload FROM events
             WHERE ts >= ?1 AND type IN ('session.state', 'turn.end', 'approval.requested', 'approval.resolved')
             ORDER BY ts, seq",
        )?;
        let rows = st
            .query_map(params![since.unwrap_or(i64::MIN)], |r| {
                let session_id: String = r.get(0)?;
                let kind: String = r.get(1)?;
                let ts: i64 = r.get(2)?;
                let p: Value = json_parse(&r.get::<_, String>(3)?)?;
                let what = match kind.as_str() {
                    "session.state" => match p["prompt_seq"].as_i64() {
                        Some(seq) => StatWhat::TurnBegan(seq),
                        None => return Ok(None),
                    },
                    "turn.end" => match p["prompt_seq"].as_i64() {
                        Some(seq) => StatWhat::TurnEnded(seq),
                        None => return Ok(None),
                    },
                    "approval.requested" => StatWhat::Asked {
                        approval_id: p["approval_id"].as_str().unwrap_or_default().to_string(),
                        connector: p["connector_name"].as_str().unwrap_or_default().to_string(),
                        builtin: p["connector_id"].as_str() == Some(BUILTIN_CONNECTOR_ID),
                        tool: p["tool"].as_str().unwrap_or_default().to_string(),
                        command: {
                            let words = |v: &Value| -> Vec<String> {
                                v.as_array().map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_string)).collect()).unwrap_or_default()
                            };
                            let rule = words(&p["arguments"]["allow_rule"]);
                            if rule.is_empty() { words(&p["arguments"]["argv"]).into_iter().take(2).collect() } else { rule }
                        },
                    },
                    _ => StatWhat::Answered {
                        approval_id: p["approval_id"].as_str().unwrap_or_default().to_string(),
                        approved: p["decision"].as_str() == Some("approve"),
                        by_person: p["timed_out"].as_bool() != Some(true) && p["withdrawn"].as_bool() != Some(true),
                    },
                };
                Ok(Some(StatEvent { session_id, ts, what }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().flatten().collect())
    }

    pub fn events_count_after(&self, session_id: &str, after_seq: i64) -> Result<usize> {
        let n: i64 = self.db().query_row(
            "SELECT COUNT(*) FROM events WHERE session_id = ?1 AND seq > ?2",
            params![session_id, after_seq],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as usize)
    }
}
