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
    /// Its turn for that message finished, with any token usage reported.
    TurnEnded { seq: i64, tokens: TokenStats },
    /// A tool call was made (counted toward autonomy ratio).
    ToolCall,
    /// A person sent a prompt (`remote`: paired remote device rather than local).
    Prompt { remote: bool },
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
    Answered {
        approval_id: String,
        approved: bool,
        by_person: bool,
        remote: bool,
    },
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

    /// Fetch a single persisted event by `(session_id, seq)`.
    pub fn event_get(&self, session_id: &str, seq: i64) -> Result<Option<Event>> {
        self.db()
            .query_row(
                "SELECT session_id, seq, type, payload, ts FROM events
                 WHERE session_id = ?1 AND seq = ?2",
                params![session_id, seq],
                row_event,
            )
            .optional()
            .map_err(Into::into)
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
    /// Whether the prompt recorded at `seq` still waits for the agent.
    pub fn prompt_is_queued(&self, session_id: &str, seq: i64) -> Result<bool> {
        let db = self.db();
        let n: i64 = db.query_row(
            "SELECT COUNT(*) FROM prompt_ids WHERE session_id = ?1 AND seq = ?2 AND status = 'queued'",
            params![session_id, seq],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Whether the session's log holds an event of this kind.
    pub fn has_event(&self, session_id: &str, kind: EventType) -> Result<bool> {
        let db = self.db();
        let n: i64 = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE session_id = ?1 AND type = ?2)",
            params![session_id, kind.as_str()],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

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

    /// Copy a parent session's event history up to `cutoff_seq` (inclusive, or
    /// all events when `None`) into a newly-inserted forked child session,
    /// followed by the child's `created` fork-boundary event.
    ///
    /// Ephemeral side conversations, queued/dropped prompts and terminal
    /// `ended`/`failed` state events are omitted, and `prompt_seq`/`cutoff_seq`
    /// references are remapped to the new sequential numbering. Returns
    /// `(fork_boundary_seq, referenced_attachment_ids)`.
    pub fn fork_copy_events(
        &self,
        parent_id: &str,
        child_id: &str,
        cutoff_seq: Option<i64>,
        origin: &SessionForkOrigin,
        create_payload: Value,
    ) -> Result<(i64, Vec<String>)> {
        let mut db = self.db();
        let tx = db.transaction()?;

        let mut skipped_prompts: std::collections::HashSet<i64> = std::collections::HashSet::new();
        {
            let mut st = tx.prepare(
                "SELECT seq FROM prompt_ids WHERE session_id = ?1 AND status IN ('queued', 'dropped')",
            )?;
            let rows = st.query_map(params![parent_id], |r| r.get::<_, i64>(0))?;
            for seq in rows.flatten() {
                skipped_prompts.insert(seq);
            }
        }

        let parent_events: Vec<Event> = {
            let mut st = tx.prepare(
                "SELECT session_id, seq, type, payload, ts FROM events
                 WHERE session_id = ?1 AND (?2 IS NULL OR seq <= ?2)
                 ORDER BY seq",
            )?;
            let rows = st
                .query_map(params![parent_id, cutoff_seq], row_event)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };

        let active_parent = agenthost_proto::active_events(&parent_events);
        let mut seq_map: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
        let mut new_seq: i64 = 0;
        let mut attachments: Vec<String> = Vec::new();
        let mut last_ts = now_ms();

        for ev in active_parent {
            match ev.kind {
                EventType::SideQuestion
                | EventType::SideMessage
                | EventType::SideEnd
                | EventType::PromptDropped => continue,
                EventType::Prompt if skipped_prompts.contains(&ev.seq) => continue,
                EventType::SessionState => {
                    let st = ev.payload["state"].as_str();
                    if matches!(st, Some("ended" | "failed")) {
                        continue;
                    }
                    // Drop `running` transitions belonging to a skipped prompt.
                    if let Some(pseq) = ev.payload["prompt_seq"].as_i64() {
                        if skipped_prompts.contains(&pseq) {
                            continue;
                        }
                    }
                }
                _ => {}
            }

            let mut payload = ev.payload.clone();
            // Remap seq cross-references to the child's numbering.
            if let Some(old_pseq) = payload.get("prompt_seq").and_then(Value::as_i64) {
                if let Some(&mapped) = seq_map.get(&old_pseq) {
                    payload["prompt_seq"] = Value::from(mapped);
                }
            }
            if ev.kind == EventType::SessionCursor {
                // ACP cursors belong to the parent's ACP session, not the new fork.
                payload["can_fork"] = Value::Bool(false);
                if let Some(old_cut) = payload.get("cutoff_seq").and_then(Value::as_i64) {
                    let mapped = seq_map
                        .iter()
                        .filter(|&(&k, _)| k <= old_cut)
                        .max_by_key(|&(&k, _)| k)
                        .map(|(_, &v)| v)
                        .unwrap_or(new_seq);
                    payload["cutoff_seq"] = Value::from(mapped);
                }
            }

            // Collect kept attachments so the host can hardlink them into the child.
            if ev.kind == EventType::Prompt {
                if let Some(arr) = payload["attachments"].as_array() {
                    for a in arr {
                        if let Some(id) = a["attachment_id"].as_str() {
                            attachments.push(id.to_string());
                        }
                    }
                }
            } else if ev.kind == EventType::AgentFile {
                if let Some(id) = payload["attachment"]["attachment_id"].as_str() {
                    attachments.push(id.to_string());
                }
                if let Some(id) = payload["poster"]["attachment_id"].as_str() {
                    attachments.push(id.to_string());
                }
            }

            new_seq += 1;
            seq_map.insert(ev.seq, new_seq);
            last_ts = ev.ts;
            tx.execute(
                "INSERT INTO events (session_id, seq, type, payload, ts) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![child_id, new_seq, ev.kind.as_str(), payload.to_string(), ev.ts],
            )?;
        }

        // Update child's last_seq before appending the fork boundary event.
        tx.execute(
            "UPDATE sessions SET last_seq = ?2, updated_at = ?3 WHERE session_id = ?1",
            params![child_id, new_seq, last_ts],
        )?;
        let boundary = append_in_tx(&tx, child_id, EventType::SessionState, create_payload)?;
        tx.execute(
            "UPDATE sessions
             SET forked_from_session_id = ?2, forked_from_title = ?3, forked_from_branch = ?4, forked_base_seq = ?5
             WHERE session_id = ?1",
            params![
                child_id,
                origin.session_id,
                origin.title,
                origin.branch,
                boundary.seq,
            ],
        )?;
        tx.commit()?;
        attachments.sort();
        attachments.dedup();
        Ok((boundary.seq, attachments))
    }

    /// What `stats.get` counts from: when turns began and ended, approvals
    /// asked and answered, tool calls, and human prompts, from `since` (ms) on,
    /// oldest first. Inherited events copied into a forked session
    /// (`seq <= forked_base_seq`) are excluded so turns and approvals are never
    /// double-counted.
    pub fn stat_events(&self, since: Option<i64>) -> Result<Vec<StatEvent>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT e.session_id, e.type, e.ts,
                    CASE
                        WHEN e.type = 'tool.call' THEN NULL
                        WHEN e.type = 'prompt' THEN json_extract(e.payload, '$.device')
                        ELSE e.payload
                    END
             FROM events e
             JOIN sessions s ON s.session_id = e.session_id
             WHERE e.ts >= ?1
               AND e.seq > COALESCE(s.forked_base_seq, 0)
               AND e.type IN ('session.state', 'turn.end', 'approval.requested', 'approval.resolved', 'tool.call', 'prompt')
             ORDER BY e.ts, e.seq",
        )?;
        let rows = st
            .query_map(params![since.unwrap_or(i64::MIN)], |r| {
                let session_id: String = r.get(0)?;
                let kind: String = r.get(1)?;
                let ts: i64 = r.get(2)?;
                let raw: Option<String> = r.get(3)?;
                let what = match kind.as_str() {
                    "tool.call" => StatWhat::ToolCall,
                    "prompt" => match raw.as_deref() {
                        Some("") | Some("automation") | None => return Ok(None),
                        Some(device) => StatWhat::Prompt { remote: device != "local" },
                    },
                    _ => {
                        let p: Value = json_parse(raw.as_deref().unwrap_or("{}"))?;
                        match kind.as_str() {
                            "session.state" => match p["prompt_seq"].as_i64() {
                                Some(seq) => StatWhat::TurnBegan(seq),
                                None => return Ok(None),
                            },
                            "turn.end" => match p["prompt_seq"].as_i64() {
                                Some(seq) => StatWhat::TurnEnded { seq, tokens: parse_usage(&p["usage"]) },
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
                            _ => {
                                let device = p["device"].as_str().unwrap_or_default();
                                let by_person = p["timed_out"].as_bool() != Some(true)
                                    && p["withdrawn"].as_bool() != Some(true)
                                    && device != "timeout"
                                    && device != "session ended";
                                let remote = by_person && !device.is_empty() && device != "local" && device != "automation";
                                StatWhat::Answered {
                                    approval_id: p["approval_id"].as_str().unwrap_or_default().to_string(),
                                    approved: p["decision"].as_str() == Some("approve"),
                                    by_person,
                                    remote,
                                }
                            }
                        }
                    }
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

    /// All non-inherited events since `since` (ms) needed for `usage.get`.
    pub fn usage_events(&self, since: Option<i64>) -> Result<Vec<Event>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT e.session_id, e.seq, e.type, e.payload, e.ts
             FROM events e
             JOIN sessions s ON s.session_id = e.session_id
             WHERE e.ts >= ?1
               AND e.seq > COALESCE(s.forked_base_seq, 0)
               AND e.type IN (
                   'session.state', 'prompt', 'turn.end', 'tool.call', 'tool.result',
                   'approval.requested', 'approval.resolved', 'net.denied',
                   'side.question', 'side.end', 'subagent.message',
                   'session.rewound', 'prompt.dropped'
               )
             ORDER BY e.ts, e.seq",
        )?;
        let rows = st
            .query_map(params![since.unwrap_or(i64::MIN)], row_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The `turn.end` events since `since`, a session's own only: what the
    /// quota screen adds up, without loading every tool call of the week.
    pub fn turn_end_events(&self, since: i64) -> Result<Vec<Event>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT e.session_id, e.seq, e.type, e.payload, e.ts
             FROM events e
             JOIN sessions s ON s.session_id = e.session_id
             WHERE e.ts >= ?1
               AND e.seq > COALESCE(s.forked_base_seq, 0)
               AND e.type = 'turn.end'
             ORDER BY e.ts, e.seq",
        )?;
        let rows = st
            .query_map(params![since], row_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// All non-inherited events for one session (`usage.session`).
    pub fn session_usage_events(&self, session_id: &str) -> Result<Vec<Event>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT e.session_id, e.seq, e.type, e.payload, e.ts
             FROM events e
             JOIN sessions s ON s.session_id = e.session_id
             WHERE e.session_id = ?1
               AND e.seq > COALESCE(s.forked_base_seq, 0)
             ORDER BY e.seq",
        )?;
        let rows = st
            .query_map(params![session_id], row_event)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Count checkpoints recorded for one session.
    pub fn session_checkpoint_count(&self, session_id: &str) -> Result<u32> {
        let n: i64 = self.db().query_row(
            "SELECT (SELECT COUNT(*) FROM session_checkpoints WHERE session_id = ?1)
                  + (SELECT COUNT(*) FROM session_turn_checkpoints WHERE session_id = ?1)",
            params![session_id],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u32)
    }

    /// Record one forwarded model gateway request's observed telemetry.
    pub fn gateway_request_insert(&self, r: &GatewayRequestRow) -> Result<()> {
        self.db().execute(
            "INSERT INTO gateway_requests
             (session_id, gateway, model, ts, ttft_ms, duration_ms, input_tokens, cached_tokens, output_tokens, reasoning_tokens, cost_usd, cost_exact)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                r.session_id,
                r.gateway,
                r.model,
                r.ts,
                r.ttft_ms,
                r.duration_ms,
                r.input_tokens as i64,
                r.cached_tokens as i64,
                r.output_tokens as i64,
                r.reasoning_tokens as i64,
                r.cost_usd,
                r.cost_exact as i64,
            ],
        )?;
        Ok(())
    }

    /// All gateway requests recorded at or after `since` (ms).
    pub fn gateway_requests_since(&self, since: Option<i64>) -> Result<Vec<GatewayRequestRow>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT session_id, gateway, model, ts, ttft_ms, duration_ms,
                    input_tokens, cached_tokens, output_tokens, reasoning_tokens,
                    cost_usd, cost_exact
             FROM gateway_requests
             WHERE ts >= ?1
             ORDER BY ts",
        )?;
        let rows = st
            .query_map(params![since.unwrap_or(i64::MIN)], row_gateway_req)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Gateway requests for one session.
    pub fn gateway_requests_for_session(&self, session_id: &str) -> Result<Vec<GatewayRequestRow>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT session_id, gateway, model, ts, ttft_ms, duration_ms,
                    input_tokens, cached_tokens, output_tokens, reasoning_tokens,
                    cost_usd, cost_exact
             FROM gateway_requests
             WHERE session_id = ?1
             ORDER BY ts",
        )?;
        let rows = st
            .query_map(params![session_id], row_gateway_req)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

/// One forwarded model-gateway HTTP request observed by [`crate::model_gateways`].
#[derive(Debug, Clone, PartialEq)]
pub struct GatewayRequestRow {
    pub session_id: String,
    pub gateway: String,
    pub model: Option<String>,
    pub ts: i64,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_usd: Option<f64>,
    pub cost_exact: bool,
}

fn row_gateway_req(r: &Row) -> rusqlite::Result<GatewayRequestRow> {
    Ok(GatewayRequestRow {
        session_id: r.get(0)?,
        gateway: r.get(1)?,
        model: r.get(2)?,
        ts: r.get(3)?,
        ttft_ms: r.get(4)?,
        duration_ms: r.get(5)?,
        input_tokens: r.get::<_, i64>(6)?.max(0) as u64,
        cached_tokens: r.get::<_, i64>(7)?.max(0) as u64,
        output_tokens: r.get::<_, i64>(8)?.max(0) as u64,
        reasoning_tokens: r.get::<_, i64>(9)?.max(0) as u64,
        cost_usd: r.get(10)?,
        cost_exact: r.get::<_, i64>(11)? != 0,
    })
}

/// Parse ACP / provider `usage` objects from a `turn.end` event into
/// non-overlapping `(input, cached, output)` counts.
pub(crate) fn parse_usage(v: &Value) -> TokenStats {
    let Some(obj) = v.as_object() else { return TokenStats::default() };
    let get = |keys: &[&str]| -> u64 {
        keys.iter().find_map(|k| obj.get(*k).and_then(Value::as_u64)).unwrap_or(0)
    };
    let raw_in = get(&["inputTokens", "input_tokens"]);
    let raw_out = get(&["outputTokens", "output_tokens"]);
    let cached_read = get(&[
        "cachedReadTokens",
        "cached_read_tokens",
        "cacheReadInputTokens",
        "cache_read_input_tokens",
    ]);
    let cached_write = get(&[
        "cachedWriteTokens",
        "cached_write_tokens",
        "cacheCreationInputTokens",
        "cache_creation_input_tokens",
    ]);
    let thought = get(&["thoughtTokens", "thought_tokens", "reasoningTokens", "reasoning_tokens"]);
    let raw_total = get(&["totalTokens", "total_tokens"]);

    // Disambiguate whether `raw_in` already includes `cached_read` (ACP / OpenAI style)
    // or excludes it (Anthropic raw SDK style).
    let in_includes_cached = if cached_read == 0 {
        false
    } else if raw_total > 0 {
        let sum_included = raw_in.saturating_add(raw_out).saturating_add(thought);
        let sum_excluded = sum_included.saturating_add(cached_read).saturating_add(cached_write);
        raw_total.abs_diff(sum_included) <= raw_total.abs_diff(sum_excluded) && raw_in >= cached_read
    } else {
        raw_in >= cached_read
    };

    let input = if in_includes_cached {
        raw_in.saturating_sub(cached_read)
    } else {
        raw_in.saturating_add(cached_write)
    };
    // Include thought tokens in output when they aren't already folded into `raw_out`.
    let output = if thought > 0 && raw_total > 0 {
        let base = input.saturating_add(cached_read).saturating_add(raw_out);
        if raw_total.abs_diff(base.saturating_add(thought)) < raw_total.abs_diff(base) {
            raw_out.saturating_add(thought)
        } else {
            raw_out
        }
    } else {
        raw_out.saturating_add(thought)
    };
    TokenStats { input, cached: cached_read, output }
}
