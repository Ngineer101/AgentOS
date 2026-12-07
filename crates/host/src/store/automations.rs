//! Automations, automation runs, and webhook delivery deduplication.

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};

use crate::util::now_ms;

use super::{enum_parse, enum_str, json_parse, Store};

/// An automation as stored, before the host adds what it derives (schedule
/// text, last run, webhook URL).
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationRow {
    pub automation: Automation,
    pub hook_id: Option<String>,
    pub last_delivery: Option<WebhookDelivery>,
}

const AUTO_COLS: &str = "automation_id, name, enabled, workspace_id, agent, profile_id, prompt, trigger, auto_approve, max_minutes, hook_id, next_run_at, last_delivery, created_at, updated_at, check_cmd";
/// Read with an automation, written only by [`Store::automation_set_check`].
const AUTO_SELECT: &str = "automation_id, name, enabled, workspace_id, agent, profile_id, prompt, trigger, auto_approve, max_minutes, hook_id, next_run_at, last_delivery, created_at, updated_at, check_cmd, check_status";

fn row_automation(r: &Row) -> rusqlite::Result<AutomationRow> {
    Ok(AutomationRow {
        automation: Automation {
            automation_id: r.get(0)?,
            name: r.get(1)?,
            enabled: r.get::<_, i64>(2)? != 0,
            workspace_id: r.get(3)?,
            agent: enum_parse(&r.get::<_, String>(4)?)?,
            profile_id: r.get(5)?,
            prompt: r.get(6)?,
            trigger: json_parse(&r.get::<_, String>(7)?)?,
            auto_approve: json_parse(&r.get::<_, String>(8)?)?,
            max_minutes: r.get(9)?,
            next_run_at: r.get(11)?,
            created_at: r.get(13)?,
            updated_at: r.get(14)?,
            schedule_text: None,
            last_run: None,
            webhook: None,
            check: r.get::<_, Option<String>>(15)?.map(|s| json_parse(&s)).transpose()?,
            check_status: r.get::<_, Option<String>>(16)?.map(|s| json_parse(&s)).transpose()?,
        },
        hook_id: r.get(10)?,
        last_delivery: r.get::<_, Option<String>>(12)?.map(|s| json_parse(&s)).transpose()?,
    })
}

const RUN_COLS: &str = "run_id, automation_id, session_id, trigger, scheduled_for, started_at, finished_at, outcome, summary, detail";

fn row_run(r: &Row) -> rusqlite::Result<AutomationRun> {
    Ok(AutomationRun {
        run_id: r.get(0)?,
        automation_id: r.get(1)?,
        session_id: r.get(2)?,
        trigger: enum_parse(&r.get::<_, String>(3)?)?,
        scheduled_for: r.get(4)?,
        started_at: r.get(5)?,
        finished_at: r.get(6)?,
        outcome: enum_parse(&r.get::<_, String>(7)?)?,
        summary: r.get(8)?,
        detail: r.get(9)?,
    })
}

impl Store {
    // ---- automations ----

    pub fn automation_save(&self, row: &AutomationRow) -> Result<()> {
        let a = &row.automation;
        self.db().execute(
            &format!(
                "INSERT INTO automations ({AUTO_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
                 ON CONFLICT(automation_id) DO UPDATE SET name = excluded.name, enabled = excluded.enabled,
                 workspace_id = excluded.workspace_id, agent = excluded.agent, profile_id = excluded.profile_id,
                 prompt = excluded.prompt, trigger = excluded.trigger, auto_approve = excluded.auto_approve,
                 max_minutes = excluded.max_minutes, hook_id = excluded.hook_id, next_run_at = excluded.next_run_at,
                 last_delivery = excluded.last_delivery, updated_at = excluded.updated_at, check_cmd = excluded.check_cmd"
            ),
            params![
                a.automation_id,
                a.name,
                a.enabled as i64,
                a.workspace_id,
                enum_str(&a.agent),
                a.profile_id,
                a.prompt,
                serde_json::to_string(&a.trigger)?,
                serde_json::to_string(&a.auto_approve)?,
                a.max_minutes,
                row.hook_id,
                a.next_run_at,
                row.last_delivery.as_ref().map(serde_json::to_string).transpose()?,
                a.created_at,
                a.updated_at,
                a.check.as_ref().map(serde_json::to_string).transpose()?
            ],
        )?;
        Ok(())
    }

    /// What became of an automation's latest check, and (when it started a
    /// run) the hash of what it printed. `None` for both forgets them.
    pub fn automation_set_check(&self, id: &str, status: Option<&CheckStatus>, started_hash: Option<Option<&str>>) -> Result<()> {
        let status = status.map(serde_json::to_string).transpose()?;
        match started_hash {
            Some(h) => self.db().execute(
                "UPDATE automations SET check_status = ?2, check_hash = ?3 WHERE automation_id = ?1",
                params![id, status, h],
            )?,
            None => self.db().execute("UPDATE automations SET check_status = ?2 WHERE automation_id = ?1", params![id, status])?,
        };
        Ok(())
    }

    /// The hash of the check output that last started a run.
    pub fn automation_check_hash(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .db()
            .query_row("SELECT check_hash FROM automations WHERE automation_id = ?1", params![id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten())
    }

    pub fn automation_get(&self, id: &str) -> Result<Option<AutomationRow>> {
        Ok(self
            .db()
            .query_row(&format!("SELECT {AUTO_SELECT} FROM automations WHERE automation_id = ?1"), params![id], row_automation)
            .optional()?)
    }

    pub fn automation_by_hook(&self, hook_id: &str) -> Result<Option<AutomationRow>> {
        Ok(self
            .db()
            .query_row(&format!("SELECT {AUTO_SELECT} FROM automations WHERE hook_id = ?1"), params![hook_id], row_automation)
            .optional()?)
    }

    pub fn automation_list(&self) -> Result<Vec<AutomationRow>> {
        let db = self.db();
        let mut st = db.prepare(&format!("SELECT {AUTO_SELECT} FROM automations ORDER BY created_at"))?;
        let rows = st.query_map([], row_automation)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn automation_set_next_run(&self, id: &str, at: Option<i64>) -> Result<()> {
        self.db().execute("UPDATE automations SET next_run_at = ?2 WHERE automation_id = ?1", params![id, at])?;
        Ok(())
    }

    pub fn automation_set_last_delivery(&self, id: &str, d: &WebhookDelivery) -> Result<()> {
        self.db().execute(
            "UPDATE automations SET last_delivery = ?2 WHERE automation_id = ?1",
            params![id, serde_json::to_string(d)?],
        )?;
        Ok(())
    }

    /// Delete an automation and its run history (its sessions stay).
    pub fn automation_remove(&self, id: &str) -> Result<bool> {
        Ok(self.db().execute("DELETE FROM automations WHERE automation_id = ?1", params![id])? > 0)
    }

    // ---- automation runs ----

    pub fn run_insert(&self, r: &AutomationRun, dedupe_key: Option<&str>) -> Result<()> {
        self.db().execute(
            &format!("INSERT INTO automation_runs ({RUN_COLS}, dedupe_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
            params![
                r.run_id,
                r.automation_id,
                r.session_id,
                enum_str(&r.trigger),
                r.scheduled_for,
                r.started_at,
                r.finished_at,
                enum_str(&r.outcome),
                r.summary,
                r.detail,
                dedupe_key
            ],
        )?;
        Ok(())
    }

    pub fn run_set_session(&self, run_id: &str, session_id: &str) -> Result<()> {
        self.db().execute("UPDATE automation_runs SET session_id = ?2 WHERE run_id = ?1", params![run_id, session_id])?;
        Ok(())
    }

    /// Record how a run ended. Only a running run changes.
    pub fn run_finish(&self, run_id: &str, outcome: RunOutcome, summary: Option<&str>, detail: Option<&str>) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE automation_runs SET outcome = ?2, finished_at = ?3, summary = COALESCE(?4, summary), detail = COALESCE(?5, detail)
             WHERE run_id = ?1 AND outcome = 'running'",
            params![run_id, enum_str(&outcome), now_ms(), summary, detail],
        )? > 0)
    }

    pub fn run_get(&self, run_id: &str) -> Result<Option<AutomationRun>> {
        Ok(self
            .db()
            .query_row(&format!("SELECT {RUN_COLS} FROM automation_runs WHERE run_id = ?1"), params![run_id], row_run)
            .optional()?)
    }

    /// Newest first.
    pub fn run_list(&self, automation_id: &str, before: Option<i64>, limit: usize) -> Result<Vec<AutomationRun>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {RUN_COLS} FROM automation_runs WHERE automation_id = ?1 AND started_at < ?2
             ORDER BY started_at DESC, rowid DESC LIMIT ?3"
        ))?;
        let rows = st
            .query_map(params![automation_id, before.unwrap_or(i64::MAX), limit as i64], row_run)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn runs_running(&self) -> Result<Vec<AutomationRun>> {
        let db = self.db();
        let mut st = db.prepare(&format!("SELECT {RUN_COLS} FROM automation_runs WHERE outcome = 'running'"))?;
        let rows = st.query_map([], row_run)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Whether a run with this dedupe key started at or after `since`.
    pub fn run_dedupe_hit(&self, automation_id: &str, key: &str, since: i64) -> Result<bool> {
        Ok(self.db().query_row(
            "SELECT COUNT(*) > 0 FROM automation_runs WHERE automation_id = ?1 AND dedupe_key = ?2 AND started_at >= ?3 AND outcome != 'skipped'",
            params![automation_id, key, since],
            |r| r.get(0),
        )?)
    }

    /// Remember a webhook delivery id; false if it was seen already. Ids
    /// older than a week are forgotten (the relay keeps deliveries a day).
    pub fn hook_delivery_first(&self, delivery_id: &str) -> Result<bool> {
        let db = self.db();
        let now = now_ms();
        db.execute("DELETE FROM hook_deliveries WHERE received_at < ?1", params![now - 7 * 86_400_000])?;
        Ok(db.execute(
            "INSERT OR IGNORE INTO hook_deliveries (delivery_id, received_at) VALUES (?1, ?2)",
            params![delivery_id, now],
        )? > 0)
    }
}
