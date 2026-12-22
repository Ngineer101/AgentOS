//! Structured untrusted agent decisions (`agenthost__ask_decision`, protocol 37).
//!
//! Deliberately isolated from `approvals.rs`: an agent decision carries zero
//! host privileges, never runs a command, and never grants network or
//! credential access. It only blocks the MCP tool call until the user picks an
//! option (or defers) on desktop or phone, then returns that choice as plain
//! text to the agent.

use super::*;

/// Ask the user to pick between 2–4 structured options.
pub const ASK_DECISION_TOOL: &str = "agenthost__ask_decision";

/// Kept intentionally concise (~520 bytes) so it fits easily inside
/// Antigravity's eager 44 KB MCP tool schema budget.
pub(super) fn ask_decision_def() -> Value {
    json!({
        "name": ASK_DECISION_TOOL,
        "description": "[AgentOS] Pause and surface a structured 2-4 option choice card on the user's desktop and phone instead of asking in prose. Returns the chosen option id and any note.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string", "description": "Short decision heading (<=160 chars)."},
                "summary": {"type": "string", "description": "1-2 sentences explaining why you paused."},
                "options": {
                    "type": "array",
                    "minItems": 2,
                    "maxItems": 4,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "label": {"type": "string"},
                            "summary": {"type": "string"},
                            "impact": {"type": "array", "items": {"type": "string"}},
                            "recommended": {"type": "boolean"},
                            "files": {"type": "array", "items": {"type": "string"}}
                        },
                        "required": ["id", "label"]
                    }
                }
            },
            "required": ["title", "summary", "options"]
        },
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false, "title": "Ask user to pick an option"}
    })
}

pub(super) struct PendingDecision {
    pub(super) info: AgentDecision,
    pub(super) tx: oneshot::Sender<(DecisionAnswerParams, String)>,
}

/// RAII guard mirroring [`approvals::ApprovalWait`]: dropping the future
/// removes the pending decision and publishes a `withdrawn` resolution so an
/// interrupted agent can never leave a stale card in the Decision Stack.
struct DecisionWait<'a> {
    gw: &'a Gateway,
    session_id: &'a str,
    decision_id: String,
    options: Vec<DecisionOption>,
    outcome: Option<(DecisionAnswerParams, String)>,
}

impl Drop for DecisionWait<'_> {
    fn drop(&mut self) {
        self.gw.decisions.lock().unwrap().remove(&self.decision_id);
        let payload = match self.outcome.take() {
            Some((ans, device)) => {
                let label = ans
                    .option_id
                    .as_deref()
                    .and_then(|id| self.options.iter().find(|o| o.id == id))
                    .map(|o| o.label.clone());
                json!({
                    "decision_id": self.decision_id,
                    "option_id": ans.option_id,
                    "option_label": label,
                    "note": ans.note,
                    "deferred": ans.defer,
                    "timed_out": device == "timeout",
                    "device": device,
                })
            }
            None => json!({
                "decision_id": self.decision_id,
                "deferred": true,
                "device": "",
                "withdrawn": true,
            }),
        };
        let _ = self
            .gw
            .ctx
            .append(self.session_id, EventType::DecisionResolved, payload);
        self.gw.ctx.bus.publish(BusMsg::DecisionChanged(DecisionChanged {
            session_id: self.session_id.to_string(),
            decision_id: self.decision_id.clone(),
            decision: None,
            resolved: true,
        }));
    }
}

fn parse_decision_args(args: &Value) -> Result<(String, String, Vec<DecisionOption>), String> {
    let title = args["title"].as_str().map(str::trim).unwrap_or("");
    if title.is_empty() {
        return Err("title must not be empty".into());
    }
    let summary = args["summary"].as_str().map(str::trim).unwrap_or("");
    if summary.is_empty() {
        return Err("summary must not be empty".into());
    }
    let raw_opts = args["options"]
        .as_array()
        .ok_or_else(|| "options must be an array of 2 to 4 choices".to_string())?;
    if raw_opts.len() < 2 || raw_opts.len() > MAX_DECISION_OPTIONS {
        return Err(format!(
            "options must contain between 2 and {MAX_DECISION_OPTIONS} choices"
        ));
    }
    let mut options = Vec::with_capacity(raw_opts.len());
    let mut seen_ids = std::collections::HashSet::new();
    for (idx, item) in raw_opts.iter().enumerate() {
        let id = item["id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate(s, 48).0)
            .unwrap_or_else(|| format!("opt_{}", idx + 1));
        if !seen_ids.insert(id.clone()) {
            return Err(format!("duplicate option id '{id}'"));
        }
        let label = item["label"].as_str().map(str::trim).unwrap_or("");
        if label.is_empty() {
            return Err(format!("option '{id}' must have a non-empty label"));
        }
        let opt_summary = item["summary"]
            .as_str()
            .map(|s| truncate(s.trim(), 320).0)
            .unwrap_or_default();
        let impact = item["impact"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| truncate(s.trim(), 48).0))
                    .filter(|s| !s.is_empty())
                    .take(4)
                    .collect()
            })
            .unwrap_or_default();
        let files = item["files"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().and_then(|s| validate_review_pin_path(s).ok()))
                    .take(8)
                    .collect()
            })
            .unwrap_or_default();
        options.push(DecisionOption {
            id,
            label: truncate(label, 96).0,
            summary: opt_summary,
            impact,
            recommended: item["recommended"].as_bool().unwrap_or(false),
            files,
        });
    }
    Ok((
        truncate(title, MAX_DECISION_TITLE).0,
        truncate(summary, MAX_DECISION_SUMMARY).0,
        options,
    ))
}

impl Gateway {
    pub fn pending_decisions(&self, session_id: Option<&str>) -> Vec<AgentDecision> {
        let mut out: Vec<AgentDecision> = self
            .decisions
            .lock()
            .unwrap()
            .values()
            .filter(|p| session_id.is_none_or(|s| p.info.session_id == s))
            .map(|p| p.info.clone())
            .collect();
        out.sort_by_key(|d| d.created_at);
        out
    }

    pub fn answer_decision(
        &self,
        p: &DecisionAnswerParams,
        who: &Principal,
    ) -> Result<(), RpcError> {
        let pending = self
            .decisions
            .lock()
            .unwrap()
            .remove(&p.decision_id)
            .ok_or_else(|| RpcError::not_found("no such pending decision"))?;
        if let Some(opt_id) = p.option_id.as_deref() {
            if !pending.info.options.iter().any(|o| o.id == opt_id) {
                // Re-insert so the caller can retry with a valid option id.
                self.decisions
                    .lock()
                    .unwrap()
                    .insert(p.decision_id.clone(), pending);
                return Err(RpcError::invalid_params(format!(
                    "unknown option_id '{opt_id}'"
                )));
            }
        }
        let mut clean = p.clone();
        clean.note = clean
            .note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate(s, 2000).0);
        let _ = pending.tx.send((clean, who.label.clone()));
        Ok(())
    }

    /// Clear any pending decisions belonging to a session that just unregistered.
    pub(super) fn drop_session_decisions(&self, session_id: &str) {
        let ids: Vec<String> = self
            .decisions
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| p.info.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.decisions.lock().unwrap().remove(&id);
        }
    }

    pub(super) async fn ask_decision_tool(
        self: &Arc<Self>,
        session_id: &str,
        args: Value,
    ) -> Value {
        let call_id = new_id("mcp");
        let base = json!({
            "tool_call_id": call_id,
            "name": "ask_decision",
            "exposed_name": ASK_DECISION_TOOL,
            "arguments": args,
            "source": "mcp",
            "connector_id": BUILTIN_CONNECTOR_ID,
            "connector_name": "AgentOS",
            "tool_kind": ToolKind::Read,
            "policy": ToolPolicy::Auto
        });
        let _ = self.ctx.append(session_id, EventType::ToolCall, base);
        let finish = |status: &str, output: &str| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                json!({
                    "tool_call_id": call_id,
                    "name": "ask_decision",
                    "status": status,
                    "output": out,
                    "truncated": truncated,
                    "source": "mcp",
                    "connector_id": BUILTIN_CONNECTOR_ID
                }),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached");
            return text_result("AgentOS: too many calls this minute; try again shortly", true);
        }
        let (title, summary, options) = match parse_decision_args(&args) {
            Ok(parsed) => parsed,
            Err(msg) => {
                finish("failed", &msg);
                return text_result(&format!("AgentOS: invalid decision request: {msg}"), true);
            }
        };
        let decision_id = new_id("dec");
        let info = AgentDecision {
            decision_id: decision_id.clone(),
            session_id: session_id.to_string(),
            title: title.clone(),
            summary: summary.clone(),
            options: options.clone(),
            created_at: now_ms(),
        };
        let _ = self.ctx.append(
            session_id,
            EventType::DecisionRequested,
            serde_json::to_value(&info).unwrap_or_default(),
        );
        let (tx, rx) = oneshot::channel();
        self.decisions.lock().unwrap().insert(
            decision_id.clone(),
            PendingDecision {
                info: info.clone(),
                tx,
            },
        );
        self.ctx.bus.publish(BusMsg::DecisionChanged(DecisionChanged {
            session_id: session_id.to_string(),
            decision_id: decision_id.clone(),
            decision: Some(info),
            resolved: false,
        }));

        let mut wait = DecisionWait {
            gw: self,
            session_id,
            decision_id: decision_id.clone(),
            options: options.clone(),
            outcome: None,
        };

        let (ans, device) = match tokio::time::timeout(APPROVAL_TIMEOUT, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => {
                finish("cancelled", "decision cancelled");
                return text_result("User dismissed the decision without choosing.", false);
            }
            Err(_) => (
                DecisionAnswerParams {
                    decision_id,
                    option_id: None,
                    note: None,
                    defer: true,
                },
                "timeout".into(),
            ),
        };
        wait.outcome = Some((ans.clone(), device.clone()));
        drop(wait);

        let reply = if device == "timeout" {
            "Decision timed out without a user response. Pause and wait for user guidance.".to_string()
        } else if ans.defer {
            match ans.note.as_deref() {
                Some(n) => format!("User deferred this decision with note: {n}"),
                None => "User deferred this decision. Pause or continue with non-blocking work.".to_string(),
            }
        } else {
            let chosen = ans
                .option_id
                .as_deref()
                .and_then(|id| options.iter().find(|o| o.id == id));
            let mut out = match chosen {
                Some(opt) => format!("User selected option '{}' ({}).", opt.id, opt.label),
                None => "User replied without selecting a preset option.".to_string(),
            };
            if let Some(note) = ans.note.as_deref() {
                out.push_str(&format!("\nUser note: {note}"));
            }
            out
        };
        finish("ok", &reply);
        text_result(&reply, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_decision_schema_stays_lean_for_antigravity_budget() {
        let def = ask_decision_def();
        let bytes = overflow_tools::tool_schema_bytes(&def);
        assert!(
            bytes < 1024,
            "agenthost__ask_decision schema must stay lean for Antigravity's 44KB budget, got {bytes} bytes"
        );
    }

    #[test]
    fn parses_valid_decision_and_rejects_bad_paths() {
        let args = json!({
            "title": "Choose transport strategy",
            "summary": "Keys rotate on cellular handoff.",
            "options": [
                {"id": "a", "label": "Dual-key 60s", "recommended": true, "files": ["crates/relay/noise.rs", "../escape.rs"]},
                {"id": "b", "label": "Fast 0-RTT", "impact": ["+42 LOC"]}
            ]
        });
        let (title, _, opts) = parse_decision_args(&args).unwrap();
        assert_eq!(title, "Choose transport strategy");
        assert_eq!(opts.len(), 2);
        // Unsafe traversal path is stripped silently.
        assert_eq!(opts[0].files, vec!["crates/relay/noise.rs"]);
        assert!(opts[0].recommended);
    }
}
