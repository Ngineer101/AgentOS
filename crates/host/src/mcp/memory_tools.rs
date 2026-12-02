//! Workspace memory for agents: `agenthost__memory_search`,
//! `agenthost__memory_save` and `agenthost__memory_retire` (see
//! [`crate::memories`]).
//!
//! They need no approval: a memory only reaches later sessions of the same
//! workspace, every save shows in the conversation, and the user can undo
//! it. The workspace is always the session's own, never an argument, so an
//! agent can't reach another workspace's memory.

use super::*;
use crate::memories::{self, NewMemory};

pub const MEMORY_TOOL_PREFIX: &str = "agenthost__memory_";
pub const MEMORY_SEARCH_TOOL: &str = "agenthost__memory_search";
pub const MEMORY_SAVE_TOOL: &str = "agenthost__memory_save";
pub const MEMORY_RETIRE_TOOL: &str = "agenthost__memory_retire";

/// What the gateway's instructions say about memory.
pub const INSTRUCTIONS: &str = " Workspace memory (agenthost__memory_*) is shared by every session and agent in this workspace: \
     search it before deciding something that may already be settled, and save decisions, conventions and gotchas \
     future sessions should know, with why. Keep using your own memory, if you have one, for what you know about the user.";

pub(super) fn memory_tool_defs() -> Vec<Value> {
    let kinds = json!(["decision", "convention", "gotcha", "fact"]);
    vec![
        json!({
            "name": MEMORY_SEARCH_TOOL,
            "description": "[AgentOS] Search this workspace's memory: decisions, conventions, gotchas and facts that earlier sessions \
                (by any agent) saved, each with why. Search before deciding something that may already be settled, or when \
                something about the project surprises you. Matches words, so try the names of things (files, tools, services).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words to look for."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 30, "description": "How many (default 10)."},
                    "include_old": {"type": "boolean", "description": "Also memories that were replaced or retired, to see what changed (default false)."}
                },
                "required": ["query"]
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false, "title": "Search workspace memory"}
        }),
        json!({
            "name": MEMORY_SAVE_TOOL,
            "description": format!(
                "[AgentOS] Save something future sessions in this workspace should know, for every agent: a decision and why, \
                 a convention, a gotcha (what failed and what works instead), or a fact about the setup or outside services. \
                 One fact per memory, at most {MAX_MEMORY_TEXT} characters, written to make sense on its own months from now. \
                 Not for what the code or git history already shows, what only matters to this task, or secrets. \
                 When it changes an existing memory, pass that memory's id in `replaces`; the old one is kept as history. \
                 If similar memories exist the save is held and they are returned: then replace them, or pass `confirm_new`."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The fact, in a sentence or two."},
                    "why": {"type": "string", "description": "Why it holds, or the context it came from."},
                    "kind": {"type": "string", "enum": kinds, "description": "What sort of memory it is."},
                    "replaces": {"type": "array", "items": {"type": "string"}, "description": "Ids (mem_…) of memories this one replaces."},
                    "confirm_new": {"type": "boolean", "description": "Save even though similar memories exist."}
                },
                "required": ["text", "why", "kind"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false, "title": "Save to workspace memory"}
        }),
        json!({
            "name": MEMORY_RETIRE_TOOL,
            "description": "[AgentOS] Mark a workspace memory as no longer true, when nothing replaces it (to change it, save the \
                new version with `replaces` instead). It is kept as history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "memory_id": {"type": "string", "description": "The memory's id (mem_…)."},
                    "reason": {"type": "string", "description": "Why it no longer holds."}
                },
                "required": ["memory_id", "reason"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false, "title": "Retire a workspace memory"}
        }),
    ]
}

impl Gateway {
    /// Whether sessions in this workspace have workspace memory.
    pub(super) fn memory_on(&self, workspace_id: &str) -> bool {
        matches!(self.ctx.store.workspace_get(workspace_id), Ok(Some(w)) if w.memory.enabled)
    }

    pub(super) async fn memory_tool(self: &Arc<Self>, session_id: &str, workspace_id: &str, name: &str, args: Value) -> Value {
        let call_id = new_id("mcp");
        let tool = name.trim_start_matches("agenthost__");
        let _ = self.ctx.append(
            session_id,
            EventType::ToolCall,
            json!({
                "tool_call_id": call_id, "name": tool, "exposed_name": name, "arguments": args,
                "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
                "tool_kind": if name == MEMORY_SEARCH_TOOL { ToolKind::Read } else { ToolKind::Write },
                "policy": ToolPolicy::Auto
            }),
        );
        let finish = |status: &str, output: &str, memory: Option<&Memory>| {
            let mut payload = json!({
                "tool_call_id": call_id, "name": tool, "status": status, "output": output,
                "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID
            });
            // What clients need to offer Undo on a save.
            if let Some(m) = memory {
                payload["memory_id"] = json!(m.memory_id);
            }
            let _ = self.ctx.append(session_id, EventType::ToolResult, payload);
        };
        let fail = |msg: String| {
            finish("failed", &msg, None);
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
            MEMORY_SEARCH_TOOL => {
                let Some(query) = args["query"].as_str().filter(|q| !q.trim().is_empty()) else {
                    return fail("give a `query`".into());
                };
                let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
                let old = args["include_old"].as_bool().unwrap_or(false);
                let found = match memories::search(&self.ctx, workspace_id, query, old, limit) {
                    Ok(f) => f,
                    Err(e) => return fail(format!("search failed: {e:#}")),
                };
                let ids: Vec<String> = found.iter().filter(|m| m.is_live()).map(|m| m.memory_id.clone()).collect();
                let _ = self.ctx.store.memory_mark_used(&ids);
                let out = if found.is_empty() {
                    let total = self.ctx.store.memory_count(workspace_id, true).unwrap_or(0);
                    format!("No memories match. This workspace has {total} live memories; try other words.")
                } else {
                    found.iter().map(memories::line).collect::<Vec<_>>().join("\n")
                };
                finish("completed", &format!("{} found", found.len()), None);
                text_result(&out, false)
            }
            MEMORY_SAVE_TOOL => {
                let text = args["text"].as_str().unwrap_or_default();
                let why = args["why"].as_str().unwrap_or_default();
                let kind = args["kind"].as_str().and_then(MemoryKind::parse).unwrap_or_default();
                let replaces: Vec<String> = args["replaces"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                if replaces.is_empty() && !args["confirm_new"].as_bool().unwrap_or(false) {
                    let close = memories::similar(&self.ctx, workspace_id, text).unwrap_or_default();
                    if !close.is_empty() {
                        let list = close.iter().map(memories::line).collect::<Vec<_>>().join("\n");
                        finish("completed", "held: similar memories exist", None);
                        return text_result(
                            &format!(
                                "Not saved yet: these memories look similar.\n{list}\n\
                                 If yours changes one, save again with its id in `replaces`. If it is something new, save again with `confirm_new: true`. \
                                 If one already says it, there is nothing to do."
                            ),
                            false,
                        );
                    }
                }
                let n = NewMemory {
                    workspace_id: workspace_id.to_string(),
                    text: text.to_string(),
                    why: why.to_string(),
                    kind,
                    pinned: false,
                    source: MemorySource::Agent,
                    session_id: Some(session_id.to_string()),
                    agent,
                    replaces,
                };
                match memories::add(&self.ctx, n) {
                    Ok(m) => {
                        let msg = format!("Saved {} to workspace memory: {}", m.memory_id, m.text);
                        finish("completed", &msg, Some(&m));
                        text_result(&format!("{msg}\nEvery later session in this workspace can find it."), false)
                    }
                    Err(e) => fail(e),
                }
            }
            MEMORY_RETIRE_TOOL => {
                let Some(id) = args["memory_id"].as_str().filter(|i| !i.trim().is_empty()) else {
                    return fail("give the memory's `memory_id`".into());
                };
                let reason = args["reason"].as_str().unwrap_or_default();
                match memories::retire(&self.ctx, workspace_id, id.trim(), reason) {
                    Ok(m) => {
                        let msg = format!("Retired {}: {}", m.memory_id, m.text);
                        finish("completed", &msg, None);
                        text_result(&msg, false)
                    }
                    Err(e) => fail(e),
                }
            }
            _ => fail(format!("unknown tool {name}")),
        }
    }
}
