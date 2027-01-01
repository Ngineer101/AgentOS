//! Structured untrusted agent decisions (`agenthost__ask_decision`, protocol 37/39).
//!
//! Deliberately isolated from `approvals.rs`: an agent decision carries zero
//! host privileges, never runs a command, and never grants network or
//! credential access. It only blocks the MCP tool call until the user picks
//! option(s) (or answers structured sub-questions, or defers) on desktop or
//! phone, then returns those choices as plain text to the agent.

use super::*;

/// Ask the user to pick between structured options or answer clarifying questions.
pub const ASK_DECISION_TOOL: &str = "agenthost__ask_decision";

/// Kept intentionally concise (~1.1 KB) so it fits easily inside
/// Antigravity's eager 44 KB MCP tool schema budget.
pub(super) fn ask_decision_def() -> Value {
    let opt = json!({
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
    });
    json!({
        "name": ASK_DECISION_TOOL,
        "description": "[AgentOS] Pause and surface an interactive choice card on desktop and phone instead of listing options in prose. Pass `options` (2-6) for one choice, or `questions` (1-4) to ask multiple clarifying questions together. Supports `multi_select` and `allow_other`.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string", "description": "Short heading (<=160 chars)."},
                "summary": {"type": "string", "description": "1-2 sentences of context."},
                "multi_select": {"type": "boolean"},
                "allow_other": {"type": "boolean"},
                "options": {"type": "array", "minItems": 2, "maxItems": MAX_DECISION_OPTIONS, "items": opt.clone()},
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_DECISION_QUESTIONS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "prompt": {"type": "string"},
                            "multi_select": {"type": "boolean"},
                            "allow_other": {"type": "boolean"},
                            "options": {"type": "array", "minItems": 2, "maxItems": MAX_DECISION_OPTIONS, "items": opt}
                        },
                        "required": ["id", "prompt", "options"]
                    }
                }
            },
            "required": ["title", "summary"]
        },
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false, "title": "Ask user to pick options"}
    })
}

pub(super) struct PendingDecision {
    pub(super) info: AgentDecision,
    pub(super) tx: oneshot::Sender<(DecisionAnswerParams, String)>,
}

/// RAII guard mirroring [`approvals::ApprovalWait`]: dropping the future
/// removes the pending decision and publishes a `withdrawn` resolution so an
/// interrupted agent can never leave a stale card in the UI.
struct DecisionWait<'a> {
    gw: &'a Gateway,
    session_id: &'a str,
    info: AgentDecision,
    outcome: Option<(DecisionAnswerParams, String)>,
}

impl Drop for DecisionWait<'_> {
    fn drop(&mut self) {
        self.gw
            .decisions
            .lock()
            .unwrap()
            .remove(&self.info.decision_id);
        let payload = match self.outcome.take() {
            Some((ans, device)) => build_resolved_payload(&self.info, &ans, &device),
            None => json!({
                "decision_id": self.info.decision_id,
                "title": self.info.title,
                "deferred": true,
                "device": "",
                "withdrawn": true,
            }),
        };
        let _ = self
            .gw
            .ctx
            .append(self.session_id, EventType::DecisionResolved, payload);
        self.gw
            .ctx
            .bus
            .publish(BusMsg::DecisionChanged(DecisionChanged {
                session_id: self.session_id.to_string(),
                decision_id: self.info.decision_id.clone(),
                decision: None,
                resolved: true,
            }));
    }
}

fn build_resolved_payload(
    info: &AgentDecision,
    ans: &DecisionAnswerParams,
    device: &str,
) -> Value {
    let timed_out = device == "timeout";
    if !info.questions.is_empty() {
        let mut resolved_answers = Vec::with_capacity(info.questions.len());
        let mut summary_parts = Vec::new();
        for q in &info.questions {
            if let Some(a) = ans.answers.iter().find(|x| x.question_id == q.id) {
                let labels: Vec<String> = a
                    .option_ids
                    .iter()
                    .filter_map(|oid| q.options.iter().find(|o| o.id == *oid))
                    .map(|o| o.label.clone())
                    .collect();
                let mut picked = labels.clone();
                if let Some(other) = a.other.as_deref().filter(|s| !s.is_empty()) {
                    picked.push(other.to_string());
                }
                if !picked.is_empty() {
                    summary_parts.push(format!("{}: {}", q.prompt, picked.join(", ")));
                }
                resolved_answers.push(json!({
                    "question_id": q.id,
                    "prompt": q.prompt,
                    "option_ids": a.option_ids,
                    "option_labels": labels,
                    "other": a.other,
                }));
            }
        }
        let option_label = if summary_parts.is_empty() {
            None
        } else {
            Some(truncate(&summary_parts.join(" · "), 240).0)
        };
        return json!({
            "decision_id": info.decision_id,
            "title": info.title,
            "option_id": Value::Null,
            "option_label": option_label,
            "answers": resolved_answers,
            "note": ans.note,
            "deferred": ans.defer,
            "timed_out": timed_out,
            "device": device,
        });
    }

    let mut chosen_ids: Vec<String> = ans.option_ids.clone();
    if chosen_ids.is_empty() {
        if let Some(id) = ans.option_id.as_ref() {
            chosen_ids.push(id.clone());
        }
    }
    let labels: Vec<String> = chosen_ids
        .iter()
        .filter_map(|id| info.options.iter().find(|o| o.id == *id))
        .map(|o| o.label.clone())
        .collect();
    let combined_label = if labels.is_empty() {
        ans.note.clone()
    } else {
        Some(labels.join(", "))
    };
    json!({
        "decision_id": info.decision_id,
        "title": info.title,
        "option_id": chosen_ids.first().cloned(),
        "option_label": combined_label,
        "option_ids": chosen_ids,
        "option_labels": labels,
        "note": ans.note,
        "deferred": ans.defer,
        "timed_out": timed_out,
        "device": device,
    })
}

fn parse_options(raw_opts: &[Value]) -> Result<Vec<DecisionOption>, String> {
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
    Ok(options)
}

struct ParsedDecision {
    title: String,
    summary: String,
    options: Vec<DecisionOption>,
    multi_select: bool,
    allow_other: bool,
    questions: Vec<DecisionQuestion>,
}

fn parse_decision_args(args: &Value) -> Result<ParsedDecision, String> {
    let title = args["title"].as_str().map(str::trim).unwrap_or("");
    if title.is_empty() {
        return Err("title must not be empty".into());
    }
    let summary = args["summary"].as_str().map(str::trim).unwrap_or("");
    if summary.is_empty() {
        return Err("summary must not be empty".into());
    }

    if let Some(raw_qs) = args.get("questions").and_then(Value::as_array) {
        if !raw_qs.is_empty() {
            if raw_qs.len() > MAX_DECISION_QUESTIONS {
                return Err(format!(
                    "questions must contain at most {MAX_DECISION_QUESTIONS} items"
                ));
            }
            let mut questions = Vec::with_capacity(raw_qs.len());
            let mut seen_qids = std::collections::HashSet::new();
            for (idx, q) in raw_qs.iter().enumerate() {
                let id = q["id"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| truncate(s, 48).0)
                    .unwrap_or_else(|| format!("q_{}", idx + 1));
                if !seen_qids.insert(id.clone()) {
                    return Err(format!("duplicate question id '{id}'"));
                }
                let prompt = q["prompt"].as_str().map(str::trim).unwrap_or("");
                if prompt.is_empty() {
                    return Err(format!("question '{id}' must have a non-empty prompt"));
                }
                let raw_opts = q["options"]
                    .as_array()
                    .ok_or_else(|| format!("question '{id}' options must be an array"))?;
                let options = parse_options(raw_opts)?;
                questions.push(DecisionQuestion {
                    id,
                    prompt: truncate(prompt, 240).0,
                    multi_select: q["multi_select"].as_bool().unwrap_or(false),
                    allow_other: q["allow_other"].as_bool().unwrap_or(false),
                    options,
                });
            }
            // If only 1 question was passed via `questions`, keep it in `questions` so
            // multi-question clients handle it uniformly, while also mirroring its options
            // only if empty is acceptable (protocol 37 clients still render title/summary).
            return Ok(ParsedDecision {
                title: truncate(title, MAX_DECISION_TITLE).0,
                summary: truncate(summary, MAX_DECISION_SUMMARY).0,
                options: vec![],
                multi_select: false,
                allow_other: false,
                questions,
            });
        }
    }

    let raw_opts = args["options"]
        .as_array()
        .ok_or_else(|| "provide either options (2-6 choices) or questions (1-4)".to_string())?;
    let options = parse_options(raw_opts)?;
    Ok(ParsedDecision {
        title: truncate(title, MAX_DECISION_TITLE).0,
        summary: truncate(summary, MAX_DECISION_SUMMARY).0,
        options,
        multi_select: args["multi_select"].as_bool().unwrap_or(false),
        allow_other: args["allow_other"].as_bool().unwrap_or(false),
        questions: vec![],
    })
}

fn validate_and_clean_answer(
    info: &AgentDecision,
    p: &DecisionAnswerParams,
) -> Result<DecisionAnswerParams, RpcError> {
    let mut clean = p.clone();
    clean.note = clean
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate(s, 2000).0);

    if clean.defer {
        return Ok(clean);
    }

    if !info.questions.is_empty() {
        let mut cleaned_answers = Vec::new();
        for a in &clean.answers {
            let q = info
                .questions
                .iter()
                .find(|q| q.id == a.question_id)
                .ok_or_else(|| {
                    RpcError::invalid_params(format!("unknown question_id '{}'", a.question_id))
                })?;
            let mut deduped = Vec::new();
            for oid in &a.option_ids {
                if !q.options.iter().any(|o| o.id == *oid) {
                    return Err(RpcError::invalid_params(format!(
                        "unknown option_id '{oid}' for question '{}'",
                        q.id
                    )));
                }
                if !deduped.contains(oid) {
                    deduped.push(oid.clone());
                }
            }
            if !q.multi_select && deduped.len() > 1 {
                deduped.truncate(1);
            }
            let other = a
                .other
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate(s, 1000).0);
            cleaned_answers.push(DecisionQuestionAnswer {
                question_id: q.id.clone(),
                option_ids: deduped,
                other,
            });
        }
        clean.answers = cleaned_answers;
        clean.option_id = None;
        clean.option_ids.clear();
        return Ok(clean);
    }

    // Single-question mode (single-select or multi-select).
    let mut ids: Vec<String> = Vec::new();
    for oid in &clean.option_ids {
        if !info.options.iter().any(|o| o.id == *oid) {
            return Err(RpcError::invalid_params(format!("unknown option_id '{oid}'")));
        }
        if !ids.contains(oid) {
            ids.push(oid.clone());
        }
    }
    if let Some(oid) = clean.option_id.as_deref() {
        if !info.options.iter().any(|o| o.id == oid) {
            return Err(RpcError::invalid_params(format!("unknown option_id '{oid}'")));
        }
        if !ids.iter().any(|x| x == oid) {
            ids.insert(0, oid.to_string());
        }
    }
    if !info.multi_select && ids.len() > 1 {
        ids.truncate(1);
    }
    clean.option_id = ids.first().cloned();
    clean.option_ids = ids;
    Ok(clean)
}

fn format_agent_reply(info: &AgentDecision, ans: &DecisionAnswerParams, device: &str) -> String {
    if device == "timeout" {
        return "Decision timed out without a user response. Pause and wait for user guidance."
            .to_string();
    }
    if ans.defer {
        return match ans.note.as_deref() {
            Some(n) => format!("User deferred this decision with note: {n}"),
            None => {
                "User deferred this decision. Pause or continue with non-blocking work.".to_string()
            }
        };
    }

    if !info.questions.is_empty() {
        let mut lines = vec!["User answered:".to_string()];
        for q in &info.questions {
            if let Some(a) = ans.answers.iter().find(|x| x.question_id == q.id) {
                let mut parts: Vec<String> = a
                    .option_ids
                    .iter()
                    .filter_map(|oid| q.options.iter().find(|o| o.id == *oid))
                    .map(|o| format!("'{}' ({})", o.id, o.label))
                    .collect();
                if let Some(other) = a.other.as_deref().filter(|s| !s.is_empty()) {
                    parts.push(format!("Other: {other}"));
                }
                if parts.is_empty() {
                    lines.push(format!("- [{}] {}: (no selection)", q.id, q.prompt));
                } else {
                    lines.push(format!("- [{}] {}: {}", q.id, q.prompt, parts.join(", ")));
                }
            }
        }
        if let Some(note) = ans.note.as_deref() {
            lines.push(format!("User note: {note}"));
        }
        return lines.join("\n");
    }

    let chosen: Vec<&DecisionOption> = ans
        .option_ids
        .iter()
        .filter_map(|id| info.options.iter().find(|o| o.id == *id))
        .collect();
    let mut out = if chosen.len() > 1 {
        let list: Vec<String> = chosen
            .iter()
            .map(|o| format!("'{}' ({})", o.id, o.label))
            .collect();
        format!("User selected options: {}.", list.join(", "))
    } else if let Some(opt) = chosen.first() {
        format!("User selected option '{}' ({}).", opt.id, opt.label)
    } else {
        "User replied without selecting a preset option.".to_string()
    };
    if let Some(note) = ans.note.as_deref() {
        out.push_str(&format!("\nUser note: {note}"));
    }
    out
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
        let clean = match validate_and_clean_answer(&pending.info, p) {
            Ok(c) => c,
            Err(err) => {
                // Re-insert so the caller can retry with valid ids.
                self.decisions
                    .lock()
                    .unwrap()
                    .insert(p.decision_id.clone(), pending);
                return Err(err);
            }
        };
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
            return text_result(
                "AgentOS: too many calls this minute; try again shortly",
                true,
            );
        }
        let parsed = match parse_decision_args(&args) {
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
            title: parsed.title,
            summary: parsed.summary,
            options: parsed.options,
            created_at: now_ms(),
            multi_select: parsed.multi_select,
            allow_other: parsed.allow_other,
            questions: parsed.questions,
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
        self.ctx
            .bus
            .publish(BusMsg::DecisionChanged(DecisionChanged {
                session_id: session_id.to_string(),
                decision_id: decision_id.clone(),
                decision: Some(info.clone()),
                resolved: false,
            }));

        let mut wait = DecisionWait {
            gw: self,
            session_id,
            info: info.clone(),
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
                    option_ids: vec![],
                    answers: vec![],
                    note: None,
                    defer: true,
                },
                "timeout".into(),
            ),
        };
        wait.outcome = Some((ans.clone(), device.clone()));
        drop(wait);

        let reply = format_agent_reply(&info, &ans, &device);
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
            bytes < 1600,
            "agenthost__ask_decision schema must stay lean for Antigravity's 44KB budget, got {bytes} bytes"
        );
    }

    #[test]
    fn parses_valid_decision_and_rejects_bad_paths() {
        let args = json!({
            "title": "Choose transport strategy",
            "summary": "Keys rotate on cellular handoff.",
            "multi_select": true,
            "allow_other": true,
            "options": [
                {"id": "a", "label": "Dual-key 60s", "recommended": true, "files": ["crates/relay/noise.rs", "../escape.rs"]},
                {"id": "b", "label": "Fast 0-RTT", "impact": ["+42 LOC"]}
            ]
        });
        let parsed = parse_decision_args(&args).unwrap();
        assert_eq!(parsed.title, "Choose transport strategy");
        assert_eq!(parsed.options.len(), 2);
        assert!(parsed.multi_select);
        assert!(parsed.allow_other);
        assert_eq!(parsed.options[0].files, vec!["crates/relay/noise.rs"]);
        assert!(parsed.options[0].recommended);
    }

    #[test]
    fn parses_and_answers_multi_question_decision() {
        let args = json!({
            "title": "Release preferences",
            "summary": "Confirm rollout targets and channels.",
            "questions": [
                {
                    "id": "targets",
                    "prompt": "Which clients should we include?",
                    "multi_select": true,
                    "options": [
                        {"id": "desktop", "label": "Desktop"},
                        {"id": "ios", "label": "iOS"}
                    ]
                },
                {
                    "id": "channel",
                    "prompt": "Release channel",
                    "allow_other": true,
                    "options": [
                        {"id": "beta", "label": "Beta"},
                        {"id": "stable", "label": "Stable"}
                    ]
                }
            ]
        });
        let parsed = parse_decision_args(&args).unwrap();
        assert_eq!(parsed.questions.len(), 2);
        let info = AgentDecision {
            decision_id: "dec_1".into(),
            session_id: "ses_1".into(),
            title: parsed.title,
            summary: parsed.summary,
            options: parsed.options,
            created_at: 1,
            multi_select: parsed.multi_select,
            allow_other: parsed.allow_other,
            questions: parsed.questions,
        };
        let ans = validate_and_clean_answer(
            &info,
            &DecisionAnswerParams {
                decision_id: "dec_1".into(),
                option_id: None,
                option_ids: vec![],
                answers: vec![
                    DecisionQuestionAnswer {
                        question_id: "targets".into(),
                        option_ids: vec!["desktop".into(), "ios".into()],
                        other: None,
                    },
                    DecisionQuestionAnswer {
                        question_id: "channel".into(),
                        option_ids: vec![],
                        other: Some("Canary nightly".into()),
                    },
                ],
                note: Some("Ship Friday".into()),
                defer: false,
            },
        )
        .unwrap();
        let reply = format_agent_reply(&info, &ans, "iPhone");
        assert!(reply.contains("'desktop' (Desktop), 'ios' (iOS)"));
        assert!(reply.contains("Other: Canary nightly"));
        assert!(reply.contains("Ship Friday"));
        let resolved = build_resolved_payload(&info, &ans, "iPhone");
        assert_eq!(resolved["answers"].as_array().unwrap().len(), 2);
    }
}
