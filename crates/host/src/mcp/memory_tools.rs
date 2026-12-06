//! Workspace memory tools for agents: `agenthost__memory_read`,
//! `agenthost__memory_search`, and `agenthost__memory_write` (see
//! [`crate::memories`]).
//!
//! No approval prompt is required: memory stays inside the workspace, every
//! write shows as a visible tool card with Undo (reverting the revision), and
//! the workspace id always comes from the session's gateway registration.

use super::*;
use crate::memories;
use crate::store::{MemoryPageOp, MemoryStoreError};

pub const MEMORY_TOOL_PREFIX: &str = "agenthost__memory_";
pub const MEMORY_READ_TOOL: &str = "agenthost__memory_read";
pub const MEMORY_SEARCH_TOOL: &str = "agenthost__memory_search";
pub const MEMORY_WRITE_TOOL: &str = "agenthost__memory_write";

/// What the gateway's instructions say about workspace memory.
pub const INSTRUCTIONS: &str = " Workspace memory (agenthost__memory_*) is a shared notebook of timeless project knowledge \
     (a short Brief plus Topic Pages) used by every agent in this workspace. Read relevant topic pages with \
     agenthost__memory_read or search with agenthost__memory_search before making decisions that may already be settled. \
     Update pages immediately with agenthost__memory_write when the user asks you to remember something, states a standing \
     rule or correction, or you hit a major non-obvious project trap. Do not save routine task summaries or things already \
     obvious from the code. Keep using your own memory, if you have one, for preferences about the user.";

pub(super) fn memory_tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": MEMORY_READ_TOOL,
            "description": "[AgentOS] Read a workspace memory page (the `brief` or a topic page listed in the Topic Index) \
                by its slug. Returns its title, summary, current version, and full Markdown body.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": {"type": "string", "description": "Page slug (e.g. `brief`, `testing-ci`, `architecture-decisions`)."}
                },
                "required": ["slug"]
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false, "title": "Read workspace memory page"}
        }),
        json!({
            "name": MEMORY_SEARCH_TOOL,
            "description": "[AgentOS] Search across all workspace memory pages (Brief and Topic Pages) by keywords. \
                Returns matching page slugs, titles, summaries, and snippets; follow up with `agenthost__memory_read` for full content.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words to look for (files, tools, services, decisions)."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 15, "description": "Maximum pages to return (default 8)."}
                },
                "required": ["query"]
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false, "title": "Search workspace memory"}
        }),
        json!({
            "name": MEMORY_WRITE_TOOL,
            "description": format!(
                "[AgentOS] Create or update the workspace `brief` (max {MAX_BRIEF_TEXT} chars) or a topic page \
                 (max {MAX_TOPIC_TEXT} chars; up to {MAX_TOPICS_PER_WORKSPACE} topic pages per workspace). \
                 Use immediately when the user asks to remember something, states a standing rule or correction, \
                 or you discover a major non-obvious project trap. Do NOT save one-off task details, commit summaries, \
                 secrets, or things already obvious from the code. When updating an existing page, read it first and pass \
                 its `expected_version` so you merge with rather than clobber existing notes."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "slug": {"type": "string", "description": "Page slug (`brief`, or a lowercase kebab-case topic slug like `testing-ci`)."},
                    "title": {"type": "string", "description": "Human-readable page title (defaults to `Brief` for `brief`)."},
                    "summary": {"type": "string", "description": "One-line summary for the Topic Index (required for topic pages, max 160 chars)."},
                    "body": {"type": "string", "description": "Full Markdown body of the page."},
                    "reason": {"type": "string", "description": "Short 1-line changelog note explaining what changed and why."},
                    "expected_version": {"type": "integer", "description": "Current page version when updating an existing page (from memory_read or session start)."}
                },
                "required": ["slug", "body", "reason"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false, "title": "Update workspace memory"}
        }),
    ]
}

impl Gateway {
    /// Whether sessions in this workspace have workspace memory enabled.
    pub(super) fn memory_on(&self, workspace_id: &str) -> bool {
        matches!(self.ctx.store.workspace_get(workspace_id), Ok(Some(w)) if w.memory.enabled)
    }

    pub(super) async fn memory_tool(self: &Arc<Self>, session_id: &str, workspace_id: &str, name: &str, args: Value) -> Value {
        let call_id = new_id("mcp");
        let tool = name.trim_start_matches("agenthost__");
        let is_read = name == MEMORY_READ_TOOL || name == MEMORY_SEARCH_TOOL;
        let _ = self.ctx.append(
            session_id,
            EventType::ToolCall,
            json!({
                "tool_call_id": call_id, "name": tool, "exposed_name": name, "arguments": args,
                "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
                "tool_kind": if is_read { ToolKind::Read } else { ToolKind::Write },
                "policy": ToolPolicy::Auto
            }),
        );
        let finish = |status: &str, output: &str, revision_id: Option<&str>, slug: Option<&str>| {
            let mut payload = json!({
                "tool_call_id": call_id, "name": tool, "status": status, "output": output,
                "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID
            });
            // What clients need to offer Undo (revert) on a memory write card.
            if let Some(rev) = revision_id {
                payload["revision_id"] = json!(rev);
            }
            if let Some(s) = slug {
                payload["slug"] = json!(s);
            }
            let _ = self.ctx.append(session_id, EventType::ToolResult, payload);
        };
        let fail = |msg: String| {
            finish("failed", &msg, None, None);
            text_result(&format!("AgentOS: {msg}"), true)
        };
        if self.rate_limited(session_id) {
            return fail("too many calls this minute; try again shortly".into());
        }
        if !self.memory_on(workspace_id) {
            return fail("workspace memory is off for this workspace".into());
        }
        let agent = self
            .ctx
            .store
            .session_get(session_id)
            .ok()
            .flatten()
            .map(|s| s.agent.as_str().to_string());

        match name {
            MEMORY_READ_TOOL => {
                let raw_slug = args["slug"].as_str().unwrap_or_default();
                let slug = match memories::normalize_slug(raw_slug) {
                    Ok(s) => s,
                    Err(e) => return fail(e),
                };
                match self.ctx.store.memory_page_get(workspace_id, &slug) {
                    Ok(Some(page)) => {
                        let out = memories::format_page(&page);
                        finish("completed", &format!("read {slug} (v{})", page.version), None, Some(&slug));
                        text_result(&out, false)
                    }
                    Ok(None) => {
                        let pages = self.ctx.store.memory_page_list(workspace_id).unwrap_or_default();
                        let avail: Vec<String> = pages.iter().map(|p| p.slug.clone()).collect();
                        let msg = if avail.is_empty() {
                            format!("No memory page `{slug}` exists yet (this workspace has no memory pages).")
                        } else {
                            format!("No memory page `{slug}`. Available pages: {}", avail.join(", "))
                        };
                        finish("completed", "not found", None, Some(&slug));
                        text_result(&msg, false)
                    }
                    Err(e) => fail(format!("read failed: {e:#}")),
                }
            }
            MEMORY_SEARCH_TOOL => {
                let Some(query) = args["query"].as_str().filter(|q| !q.trim().is_empty()) else {
                    return fail("give a `query`".into());
                };
                let limit = args["limit"].as_u64().unwrap_or(8).clamp(1, 15) as usize;
                let found = match memories::search(&self.ctx, workspace_id, query, limit) {
                    Ok(f) => f,
                    Err(e) => return fail(format!("search failed: {e:#}")),
                };
                let out = if found.is_empty() {
                    let pages = self.ctx.store.memory_page_list(workspace_id).unwrap_or_default();
                    let slugs: Vec<String> = pages.iter().map(|p| p.slug.clone()).collect();
                    if slugs.is_empty() {
                        "No memory pages exist in this workspace yet.".into()
                    } else {
                        format!("No pages match. Existing pages: {}", slugs.join(", "))
                    }
                } else {
                    found
                        .iter()
                        .map(|p| {
                            format!(
                                "- **{}** (`{}`, v{}): {}\n  {}",
                                p.title,
                                p.slug,
                                p.version,
                                if p.summary.is_empty() { "Workspace brief" } else { &p.summary },
                                memories::snippet(p, query)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                finish("completed", &format!("{} found", found.len()), None, None);
                text_result(&out, false)
            }
            MEMORY_WRITE_TOOL => {
                let raw_slug = args["slug"].as_str().unwrap_or_default();
                let slug_check = match memories::normalize_slug(raw_slug) {
                    Ok(s) => s,
                    Err(e) => return fail(e),
                };
                let existing = match self.ctx.store.memory_page_get(workspace_id, &slug_check) {
                    Ok(p) => p,
                    Err(e) => return fail(format!("read failed: {e:#}")),
                };
                let expected_version = args["expected_version"].as_i64();
                if let Some(old) = &existing {
                    if expected_version.is_none() {
                        return fail(format!(
                            "page `{slug_check}` already exists (v{}). Call `agenthost__memory_read` first and pass `expected_version: {}` so existing notes are preserved.",
                            old.version, old.version
                        ));
                    }
                }
                let title_in = args["title"]
                    .as_str()
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| existing.as_ref().map(|p| p.title.as_str()))
                    .unwrap_or(if slug_check == BRIEF_SLUG { "Brief" } else { "" });
                let summary_in = args["summary"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| existing.as_ref().map(|p| p.summary.as_str()))
                    .unwrap_or("");
                let body_in = args["body"].as_str().unwrap_or_default();
                let reason = match memories::clean("reason", args["reason"].as_str().unwrap_or_default(), 200, true) {
                    Ok(r) => r,
                    Err(e) => return fail(e),
                };
                let (slug, title, summary, body) = match memories::clean_page(&slug_check, title_in, summary_in, body_in) {
                    Ok(v) => v,
                    Err(e) => return fail(e),
                };
                let op = MemoryPageOp::Upsert {
                    slug: slug.clone(),
                    title: title.clone(),
                    summary,
                    body,
                    expected_version,
                };
                let session_ids = vec![session_id.to_string()];
                match self.ctx.store.memory_apply(
                    workspace_id,
                    MemoryActor::Agent,
                    agent.as_deref(),
                    &reason,
                    &session_ids,
                    &[op],
                    None,
                ) {
                    Ok((touched, Some(rev))) => {
                        let ver = touched.first().map(|p| p.version).unwrap_or(1);
                        memories::publish(&self.ctx, workspace_id, Some(rev.revision_id.clone()));
                        let msg = format!("Updated `{slug}` (v{ver}): {reason}");
                        finish("completed", &msg, Some(&rev.revision_id), Some(&slug));
                        text_result(
                            &format!("{msg}\nRevision {} recorded; every later session in this workspace will see it.", rev.revision_id),
                            false,
                        )
                    }
                    Ok((_, None)) => {
                        let msg = format!("No changes to `{slug}` (content was identical).");
                        finish("completed", &msg, None, Some(&slug));
                        text_result(&msg, false)
                    }
                    Err(MemoryStoreError::Conflict(m))
                    | Err(MemoryStoreError::Limit(m))
                    | Err(MemoryStoreError::Invalid(m))
                    | Err(MemoryStoreError::NotFound(m)) => fail(m),
                    Err(MemoryStoreError::Db(e)) => fail(format!("save failed: {e:#}")),
                }
            }
            _ => fail(format!("unknown tool {name}")),
        }
    }
}
