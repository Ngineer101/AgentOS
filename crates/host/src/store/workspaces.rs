//! Workspaces, agent profiles, and approved skills persistence.

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};

use crate::util::now_ms;

use super::{enum_parse, enum_str, json_parse, Store};

fn row_profile(r: &Row) -> rusqlite::Result<AgentProfile> {
    Ok(AgentProfile {
        profile_id: r.get(0)?,
        agent: enum_parse(&r.get::<_, String>(1)?)?,
        name: r.get(2)?,
        config_dir: r.get(3)?,
        created_at: r.get(4)?,
    })
}
const PROFILE_COLS: &str = "profile_id, agent, name, config_dir, created_at";

/// An approved skill: the hash of the copy the host keeps of it.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillRow {
    pub skill_id: String,
    pub hash: String,
    pub approved_at: i64,
    pub everywhere: bool,
}

fn row_skill(r: &Row) -> rusqlite::Result<SkillRow> {
    Ok(SkillRow { skill_id: r.get(0)?, hash: r.get(1)?, approved_at: r.get(2)?, everywhere: r.get(3)? })
}

fn row_workspace(r: &Row) -> rusqlite::Result<Workspace> {
    Ok(Workspace {
        workspace_id: r.get(0)?,
        name: r.get(1)?,
        path: r.get(2)?,
        kind: enum_parse(&r.get::<_, String>(3)?)?,
        network: json_parse(&r.get::<_, String>(4)?)?,
        connectors: json_parse(&r.get::<_, String>(5)?)?,
        created_at: r.get(6)?,
        default_agent: match r.get::<_, Option<String>>(7)? {
            Some(a) => Some(enum_parse(&a)?),
            None => None,
        },
        default_profile_id: r.get(8)?,
        skills: match r.get::<_, Option<String>>(9)? {
            Some(s) => json_parse(&s)?,
            None => WorkspaceSkills::default(),
        },
        memory: match r.get::<_, Option<String>>(10)? {
            Some(s) => json_parse(&s)?,
            None => WorkspaceMemory::default(),
        },
    })
}
const WS_COLS: &str = "workspace_id, name, path, kind, network, connectors, created_at, default_agent, default_profile_id, skills, memory";

impl Store {
    // ---- workspaces ----

    pub fn workspace_insert(&self, w: &Workspace) -> Result<()> {
        self.db().execute(
            &format!("INSERT INTO workspaces ({WS_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
            params![
                w.workspace_id,
                w.name,
                w.path,
                enum_str(&w.kind),
                serde_json::to_string(&w.network)?,
                serde_json::to_string(&w.connectors)?,
                w.created_at,
                w.default_agent.as_ref().map(enum_str),
                w.default_profile_id,
                serde_json::to_string(&w.skills)?,
                serde_json::to_string(&w.memory)?
            ],
        )?;
        Ok(())
    }

    /// Insert a built-in workspace once; bring it back if it was removed.
    pub fn workspace_ensure(&self, w: &Workspace) -> Result<()> {
        let db = self.db();
        db.execute(
            &format!("INSERT OR IGNORE INTO workspaces ({WS_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
            params![
                w.workspace_id,
                w.name,
                w.path,
                enum_str(&w.kind),
                serde_json::to_string(&w.network)?,
                serde_json::to_string(&w.connectors)?,
                w.created_at,
                w.default_agent.as_ref().map(enum_str),
                w.default_profile_id,
                serde_json::to_string(&w.skills)?,
                serde_json::to_string(&w.memory)?
            ],
        )?;
        // The folder follows the data folder if that moved.
        db.execute(
            "UPDATE workspaces SET removed_at = NULL, path = ?2, kind = ?3 WHERE workspace_id = ?1",
            params![w.workspace_id, w.path, enum_str(&w.kind)],
        )?;
        Ok(())
    }

    pub fn workspace_update(&self, w: &Workspace) -> Result<()> {
        self.db().execute(
            "UPDATE workspaces SET name = ?2, network = ?3, connectors = ?4, skills = ?5, memory = ?6 WHERE workspace_id = ?1",
            params![
                w.workspace_id,
                w.name,
                serde_json::to_string(&w.network)?,
                serde_json::to_string(&w.connectors)?,
                serde_json::to_string(&w.skills)?,
                serde_json::to_string(&w.memory)?
            ],
        )?;
        Ok(())
    }

    pub fn workspace_remove(&self, id: &str) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE workspaces SET removed_at = ?2 WHERE workspace_id = ?1 AND removed_at IS NULL",
            params![id, now_ms()],
        )? > 0)
    }

    pub fn workspace_get(&self, id: &str) -> Result<Option<Workspace>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {WS_COLS} FROM workspaces WHERE workspace_id = ?1 AND removed_at IS NULL"),
                params![id],
                row_workspace,
            )
            .optional()?)
    }

    pub fn workspace_by_path(&self, path: &str) -> Result<Option<Workspace>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {WS_COLS} FROM workspaces WHERE path = ?1 AND removed_at IS NULL"),
                params![path],
                row_workspace,
            )
            .optional()?)
    }

    pub fn workspace_list(&self) -> Result<Vec<Workspace>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {WS_COLS} FROM workspaces WHERE removed_at IS NULL ORDER BY created_at"
        ))?;
        let rows = st
            .query_map([], row_workspace)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every workspace including removed ones, so historical stats keep real names.
    pub fn workspace_list_all(&self) -> Result<Vec<Workspace>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {WS_COLS} FROM workspaces ORDER BY created_at"
        ))?;
        let rows = st
            .query_map([], row_workspace)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn workspace_set_default_agent(
        &self,
        id: &str,
        agent: Option<AgentKind>,
        profile_id: Option<&str>,
    ) -> Result<()> {
        self.db().execute(
            "UPDATE workspaces SET default_agent = ?2, default_profile_id = ?3 WHERE workspace_id = ?1",
            params![id, agent.as_ref().map(enum_str), profile_id],
        )?;
        Ok(())
    }

    // ---- agent profiles ----

    pub fn profile_insert(&self, p: &AgentProfile) -> Result<()> {
        self.db().execute(
            &format!("INSERT INTO agent_profiles ({PROFILE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5)"),
            params![p.profile_id, enum_str(&p.agent), p.name, p.config_dir, p.created_at],
        )?;
        Ok(())
    }

    pub fn profile_get(&self, id: &str) -> Result<Option<AgentProfile>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {PROFILE_COLS} FROM agent_profiles WHERE profile_id = ?1"),
                params![id],
                row_profile,
            )
            .optional()?)
    }

    /// Every profile, by agent then name.
    pub fn profile_list(&self) -> Result<Vec<AgentProfile>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {PROFILE_COLS} FROM agent_profiles ORDER BY agent, name COLLATE NOCASE"
        ))?;
        let rows = st
            .query_map([], row_profile)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn profile_remove(&self, id: &str) -> Result<bool> {
        Ok(self
            .db()
            .execute("DELETE FROM agent_profiles WHERE profile_id = ?1", params![id])?
            > 0)
    }

    // ---- skills ----

    /// Approve a skill at `hash`, or approve what it has become.
    /// A newly approved skill is turned on in every existing workspace (unless
    /// `everywhere` is true, which already covers all workspaces without
    /// per-workspace entries); re-approving a changed skill preserves each
    /// workspace's existing choice.
    pub fn skill_approve(&self, skill_id: &str, hash: &str, everywhere: Option<bool>) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let was_approved = tx
            .query_row(
                "SELECT 1 FROM skills WHERE skill_id = ?1",
                params![skill_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        tx.execute(
            "INSERT INTO skills (skill_id, hash, approved_at, everywhere) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(skill_id) DO UPDATE SET hash = excluded.hash, approved_at = excluded.approved_at,
             everywhere = CASE WHEN ?5 THEN excluded.everywhere ELSE everywhere END",
            params![skill_id, hash, now_ms(), everywhere.unwrap_or(false), everywhere.is_some()],
        )?;
        if !was_approved && !everywhere.unwrap_or(false) {
            let workspaces = {
                let mut st = tx.prepare(&format!(
                    "SELECT {WS_COLS} FROM workspaces WHERE removed_at IS NULL ORDER BY created_at"
                ))?;
                let rows = st
                    .query_map([], row_workspace)?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            for mut w in workspaces {
                if !w.skills.enabled.iter().any(|s| s == skill_id) {
                    w.skills.enabled.push(skill_id.to_string());
                    tx.execute(
                        "UPDATE workspaces SET skills = ?2 WHERE workspace_id = ?1",
                        params![w.workspace_id, serde_json::to_string(&w.skills)?],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn skill_set_everywhere(&self, skill_id: &str, everywhere: bool) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE skills SET everywhere = ?2 WHERE skill_id = ?1",
            params![skill_id, everywhere],
        )? > 0)
    }

    pub fn skill_get(&self, skill_id: &str) -> Result<Option<SkillRow>> {
        Ok(self
            .db()
            .query_row(
                "SELECT skill_id, hash, approved_at, everywhere FROM skills WHERE skill_id = ?1",
                params![skill_id],
                row_skill,
            )
            .optional()?)
    }

    pub fn skill_list(&self) -> Result<Vec<SkillRow>> {
        let db = self.db();
        let mut st = db.prepare("SELECT skill_id, hash, approved_at, everywhere FROM skills ORDER BY skill_id")?;
        let rows = st.query_map([], row_skill)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Take a skill's approval back, in every workspace that had it on.
    pub fn skill_remove(&self, skill_id: &str) -> Result<bool> {
        let removed = self.db().execute("DELETE FROM skills WHERE skill_id = ?1", params![skill_id])? > 0;
        for mut w in self.workspace_list()? {
            if w.skills.enabled.iter().any(|s| s == skill_id) {
                w.skills.enabled.retain(|s| s != skill_id);
                self.workspace_update(&w)?;
            }
        }
        Ok(removed)
    }
}
