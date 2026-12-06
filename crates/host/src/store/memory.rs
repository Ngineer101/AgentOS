//! Workspace memory pages (Brief + Topic Pages), revisions, and pending consolidation queue.

use agenthost_proto::*;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};

use crate::util::now_ms;

use super::{json_parse, Store};

const MEMORY_PAGE_COLS: &str = "page_id, workspace_id, slug, title, summary, body, version, updated_by, agent, created_at, updated_at";

fn row_memory_page(r: &Row) -> rusqlite::Result<MemoryPage> {
    Ok(MemoryPage {
        page_id: r.get(0)?,
        workspace_id: r.get(1)?,
        slug: r.get(2)?,
        title: r.get(3)?,
        summary: r.get(4)?,
        body: r.get(5)?,
        version: r.get(6)?,
        updated_by: MemoryActor::parse(&r.get::<_, String>(7)?).unwrap_or_default(),
        agent: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

const MEMORY_REVISION_COLS: &str = "revision_id, workspace_id, actor, agent, summary, source_session_ids, changes, reverted_by, reverts, created_at";

fn row_memory_revision(r: &Row) -> rusqlite::Result<MemoryRevision> {
    Ok(MemoryRevision {
        revision_id: r.get(0)?,
        workspace_id: r.get(1)?,
        actor: MemoryActor::parse(&r.get::<_, String>(2)?).unwrap_or_default(),
        agent: r.get(3)?,
        summary: r.get(4)?,
        source_session_ids: json_parse(&r.get::<_, String>(5)?)?,
        changes: json_parse(&r.get::<_, String>(6)?)?,
        reverted_by: r.get(7)?,
        reverts: r.get(8)?,
        created_at: r.get(9)?,
    })
}

/// One page mutation inside a transactional memory revision.
#[derive(Debug, Clone)]
pub enum MemoryPageOp {
    Upsert {
        slug: String,
        title: String,
        summary: String,
        body: String,
        expected_version: Option<i64>,
    },
    Delete {
        slug: String,
    },
}

/// Domain errors from transactional workspace memory updates.
#[derive(Debug)]
pub enum MemoryStoreError {
    Conflict(String),
    Limit(String),
    NotFound(String),
    Invalid(String),
    Db(anyhow::Error),
}

impl From<rusqlite::Error> for MemoryStoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

impl From<serde_json::Error> for MemoryStoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::Db(e.into())
    }
}

impl Store {
    // ---- workspace memory (Brief + Topic Pages + Revisions) ----

    /// All pages of a workspace: `brief` first, then topic pages alphabetically by slug.
    pub fn memory_page_list(&self, workspace_id: &str) -> Result<Vec<MemoryPage>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {MEMORY_PAGE_COLS} FROM memory_pages
             WHERE workspace_id = ?1
             ORDER BY CASE WHEN slug = ?2 THEN 0 ELSE 1 END, slug ASC"
        ))?;
        let rows = st
            .query_map(params![workspace_id, BRIEF_SLUG], row_memory_page)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn memory_page_get(&self, workspace_id: &str, slug: &str) -> Result<Option<MemoryPage>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {MEMORY_PAGE_COLS} FROM memory_pages WHERE workspace_id = ?1 AND slug = ?2"),
                params![workspace_id, slug],
                row_memory_page,
            )
            .optional()?)
    }

    /// Best matching pages for an FTS5 query (see `memories::fts_query`), best first.
    pub fn memory_page_search(&self, workspace_id: &str, fts: &str, limit: usize) -> Result<Vec<MemoryPage>> {
        let db = self.db();
        let cols = MEMORY_PAGE_COLS.split(", ").map(|c| format!("p.{c}")).collect::<Vec<_>>().join(", ");
        let mut st = db.prepare(&format!(
            "SELECT {cols} FROM memory_pages_fts f JOIN memory_pages p ON p.rowid = f.rowid
             WHERE memory_pages_fts MATCH ?1 AND p.workspace_id = ?2
             ORDER BY bm25(memory_pages_fts, 3.0, 2.0, 1.0), p.updated_at DESC LIMIT ?3"
        ))?;
        let rows = st
            .query_map(params![fts, workspace_id, limit as i64], row_memory_page)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Apply one or more page mutations atomically and record a [`MemoryRevision`]
    /// if anything actually changed.
    #[allow(clippy::too_many_arguments)]
    pub fn memory_apply(
        &self,
        workspace_id: &str,
        actor: MemoryActor,
        agent: Option<&str>,
        summary: &str,
        source_session_ids: &[String],
        ops: &[MemoryPageOp],
        reverts: Option<&str>,
    ) -> std::result::Result<(Vec<MemoryPage>, Option<MemoryRevision>), MemoryStoreError> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let now = now_ms();
        let mut touched: Vec<MemoryPage> = vec![];
        let mut changes: Vec<MemoryPageChange> = vec![];

        for op in ops {
            match op {
                MemoryPageOp::Upsert { slug, title, summary: page_summary, body, expected_version } => {
                    let existing: Option<MemoryPage> = tx
                        .query_row(
                            &format!("SELECT {MEMORY_PAGE_COLS} FROM memory_pages WHERE workspace_id = ?1 AND slug = ?2"),
                            params![workspace_id, slug],
                            row_memory_page,
                        )
                        .optional()?;

                    if let Some(old) = existing {
                        if let Some(ev) = expected_version {
                            if old.version != *ev {
                                return Err(MemoryStoreError::Conflict(format!(
                                    "page `{slug}` is at version {}, not {ev}; read it again before updating",
                                    old.version
                                )));
                            }
                        }
                        if old.title == *title && old.summary == *page_summary && old.body == *body {
                            touched.push(old);
                            continue;
                        }
                        let new_ver = old.version + 1;
                        tx.execute(
                            "UPDATE memory_pages SET title = ?3, summary = ?4, body = ?5, version = ?6, updated_by = ?7, agent = ?8, updated_at = ?9
                             WHERE workspace_id = ?1 AND slug = ?2",
                            params![workspace_id, slug, title, page_summary, body, new_ver, actor.as_str(), agent, now],
                        )?;
                        let updated = MemoryPage {
                            title: title.clone(),
                            summary: page_summary.clone(),
                            body: body.clone(),
                            version: new_ver,
                            updated_by: actor,
                            agent: agent.map(str::to_string),
                            updated_at: now,
                            ..old.clone()
                        };
                        changes.push(MemoryPageChange {
                            slug: slug.clone(),
                            action: MemoryPageChangeKind::Updated,
                            before: Some(MemoryPageSnapshot {
                                title: old.title,
                                summary: old.summary,
                                body: old.body,
                            }),
                            after: Some(MemoryPageSnapshot {
                                title: updated.title.clone(),
                                summary: updated.summary.clone(),
                                body: updated.body.clone(),
                            }),
                        });
                        touched.push(updated);
                    } else {
                        if let Some(ev) = expected_version {
                            if *ev != 0 {
                                return Err(MemoryStoreError::Conflict(format!(
                                    "page `{slug}` does not exist (expected version {ev})"
                                )));
                            }
                        }
                        if slug != BRIEF_SLUG {
                            let topic_count: i64 = tx.query_row(
                                "SELECT COUNT(*) FROM memory_pages WHERE workspace_id = ?1 AND slug != ?2",
                                params![workspace_id, BRIEF_SLUG],
                                |r| r.get(0),
                            )?;
                            if topic_count as usize >= MAX_TOPICS_PER_WORKSPACE {
                                return Err(MemoryStoreError::Limit(format!(
                                    "this workspace already has {MAX_TOPICS_PER_WORKSPACE} topic pages; merge into or delete an existing page first"
                                )));
                            }
                        }
                        let page = MemoryPage {
                            page_id: crate::util::new_id("mpage"),
                            workspace_id: workspace_id.to_string(),
                            slug: slug.clone(),
                            title: title.clone(),
                            summary: page_summary.clone(),
                            body: body.clone(),
                            version: 1,
                            updated_by: actor,
                            agent: agent.map(str::to_string),
                            created_at: now,
                            updated_at: now,
                        };
                        tx.execute(
                            &format!("INSERT INTO memory_pages ({MEMORY_PAGE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
                            params![
                                page.page_id, page.workspace_id, page.slug, page.title, page.summary, page.body,
                                page.version, page.updated_by.as_str(), page.agent, page.created_at, page.updated_at
                            ],
                        )?;
                        changes.push(MemoryPageChange {
                            slug: slug.clone(),
                            action: MemoryPageChangeKind::Created,
                            before: None,
                            after: Some(MemoryPageSnapshot {
                                title: page.title.clone(),
                                summary: page.summary.clone(),
                                body: page.body.clone(),
                            }),
                        });
                        touched.push(page);
                    }
                }
                MemoryPageOp::Delete { slug } => {
                    let existing: Option<MemoryPage> = tx
                        .query_row(
                            &format!("SELECT {MEMORY_PAGE_COLS} FROM memory_pages WHERE workspace_id = ?1 AND slug = ?2"),
                            params![workspace_id, slug],
                            row_memory_page,
                        )
                        .optional()?;
                    let Some(old) = existing else {
                        continue;
                    };
                    tx.execute(
                        "DELETE FROM memory_pages WHERE workspace_id = ?1 AND slug = ?2",
                        params![workspace_id, slug],
                    )?;
                    changes.push(MemoryPageChange {
                        slug: slug.clone(),
                        action: MemoryPageChangeKind::Deleted,
                        before: Some(MemoryPageSnapshot {
                            title: old.title,
                            summary: old.summary,
                            body: old.body,
                        }),
                        after: None,
                    });
                }
            }
        }

        if changes.is_empty() {
            tx.commit()?;
            return Ok((touched, None));
        }

        let rev = MemoryRevision {
            revision_id: crate::util::new_id("mrev"),
            workspace_id: workspace_id.to_string(),
            actor,
            agent: agent.map(str::to_string),
            summary: summary.to_string(),
            source_session_ids: source_session_ids.to_vec(),
            changes,
            reverted_by: None,
            reverts: reverts.map(str::to_string),
            created_at: now,
        };
        tx.execute(
            &format!("INSERT INTO memory_revisions ({MEMORY_REVISION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"),
            params![
                rev.revision_id,
                rev.workspace_id,
                rev.actor.as_str(),
                rev.agent,
                rev.summary,
                serde_json::to_string(&rev.source_session_ids)?,
                serde_json::to_string(&rev.changes)?,
                rev.reverted_by,
                rev.reverts,
                rev.created_at,
            ],
        )?;
        tx.commit()?;
        Ok((touched, Some(rev)))
    }

    pub fn memory_revisions_list(&self, workspace_id: &str, limit: usize) -> Result<Vec<MemoryRevision>> {
        let db = self.db();
        let mut st = db.prepare(&format!(
            "SELECT {MEMORY_REVISION_COLS} FROM memory_revisions
             WHERE workspace_id = ?1
             ORDER BY created_at DESC, rowid DESC LIMIT ?2"
        ))?;
        let rows = st
            .query_map(params![workspace_id, limit as i64], row_memory_revision)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn memory_revision_get(&self, revision_id: &str) -> Result<Option<MemoryRevision>> {
        Ok(self
            .db()
            .query_row(
                &format!("SELECT {MEMORY_REVISION_COLS} FROM memory_revisions WHERE revision_id = ?1"),
                params![revision_id],
                row_memory_revision,
            )
            .optional()?)
    }

    /// Revert a revision atomically, recording a compensating revision and marking
    /// the original with `reverted_by`.
    pub fn memory_revert(&self, revision_id: &str) -> std::result::Result<MemoryRevision, MemoryStoreError> {
        let orig = self
            .memory_revision_get(revision_id)
            .map_err(MemoryStoreError::Db)?
            .ok_or_else(|| MemoryStoreError::NotFound(format!("no revision {revision_id}")))?;
        if orig.reverted_by.is_some() {
            return Err(MemoryStoreError::Invalid("that revision was already reverted".into()));
        }
        let mut inverse_ops = Vec::with_capacity(orig.changes.len());
        for ch in orig.changes.iter().rev() {
            match ch.action {
                MemoryPageChangeKind::Created => {
                    inverse_ops.push(MemoryPageOp::Delete { slug: ch.slug.clone() });
                }
                MemoryPageChangeKind::Updated | MemoryPageChangeKind::Deleted => {
                    if let Some(before) = &ch.before {
                        inverse_ops.push(MemoryPageOp::Upsert {
                            slug: ch.slug.clone(),
                            title: before.title.clone(),
                            summary: before.summary.clone(),
                            body: before.body.clone(),
                            expected_version: None,
                        });
                    }
                }
            }
        }
        let summary = if orig.summary.is_empty() {
            format!("Reverted {}", orig.revision_id)
        } else {
            format!("Reverted: {}", orig.summary)
        };
        let (_, rev_opt) = self.memory_apply(
            &orig.workspace_id,
            MemoryActor::User,
            None,
            &summary,
            &[],
            &inverse_ops,
            Some(&orig.revision_id),
        )?;
        let rev = match rev_opt {
            Some(r) => r,
            None => {
                // Pages already matched the prior state; still record the revert entry cleanly.
                let now = now_ms();
                let r = MemoryRevision {
                    revision_id: crate::util::new_id("mrev"),
                    workspace_id: orig.workspace_id.clone(),
                    actor: MemoryActor::User,
                    agent: None,
                    summary,
                    source_session_ids: vec![],
                    changes: vec![],
                    reverted_by: None,
                    reverts: Some(orig.revision_id.clone()),
                    created_at: now,
                };
                self.db().execute(
                    &format!("INSERT INTO memory_revisions ({MEMORY_REVISION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"),
                    params![
                        r.revision_id, r.workspace_id, r.actor.as_str(), r.agent, r.summary,
                        "[]", "[]", r.reverted_by, r.reverts, r.created_at
                    ],
                )?;
                r
            }
        };
        self.db().execute(
            "UPDATE memory_revisions SET reverted_by = ?2 WHERE revision_id = ?1",
            params![orig.revision_id, rev.revision_id],
        )?;
        Ok(rev)
    }

    pub fn memory_pending_add(&self, session_id: &str, workspace_id: &str, ended_at: i64) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO memory_pending_sessions (session_id, workspace_id, ended_at) VALUES (?1, ?2, ?3)",
            params![session_id, workspace_id, ended_at],
        )?;
        Ok(())
    }

    pub fn memory_pending_list(&self, workspace_id: &str) -> Result<Vec<String>> {
        let db = self.db();
        let mut st = db.prepare(
            "SELECT session_id FROM memory_pending_sessions WHERE workspace_id = ?1 ORDER BY ended_at ASC",
        )?;
        let rows = st.query_map(params![workspace_id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn memory_pending_count(&self, workspace_id: &str) -> Result<usize> {
        let n: i64 = self.db().query_row(
            "SELECT COUNT(*) FROM memory_pending_sessions WHERE workspace_id = ?1",
            params![workspace_id],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    pub fn memory_pending_clear(&self, session_ids: &[String]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for id in session_ids {
            tx.execute("DELETE FROM memory_pending_sessions WHERE session_id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn memory_state_get(&self, workspace_id: &str) -> Result<(Option<i64>, Option<String>)> {
        Ok(self
            .db()
            .query_row(
                "SELECT last_consolidated_at, last_error FROM memory_state WHERE workspace_id = ?1",
                params![workspace_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((None, None)))
    }

    pub fn memory_state_set(
        &self,
        workspace_id: &str,
        last_consolidated_at: Option<i64>,
        last_error: Option<&str>,
    ) -> Result<()> {
        self.db().execute(
            "INSERT INTO memory_state (workspace_id, last_consolidated_at, last_error) VALUES (?1, ?2, ?3)
             ON CONFLICT(workspace_id) DO UPDATE SET
               last_consolidated_at = COALESCE(excluded.last_consolidated_at, memory_state.last_consolidated_at),
               last_error = excluded.last_error",
            params![workspace_id, last_consolidated_at, last_error],
        )?;
        Ok(())
    }

    /// Read any legacy live rows from the older `memories` table, if that table
    /// exists in an upgraded database, so the first consolidation can fold them
    /// into Brief + Topic Pages without losing anything.
    pub fn memory_legacy_live(&self, workspace_id: &str) -> Result<Vec<(String, String, String)>> {
        let db = self.db();
        let exists: i64 = db.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'memories'",
            [],
            |r| r.get(0),
        )?;
        if exists == 0 {
            return Ok(vec![]);
        }
        let mut st = db.prepare(
            "SELECT kind, text, why FROM memories
             WHERE workspace_id = ?1 AND superseded_by IS NULL AND retired_at IS NULL
             ORDER BY pinned DESC, created_at DESC LIMIT 100",
        )?;
        let rows = st
            .query_map(params![workspace_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
