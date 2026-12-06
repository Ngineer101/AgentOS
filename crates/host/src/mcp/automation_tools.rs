//! `agenthost__create_automation`: an agent sets up an automation the user
//! described in words, so nobody has to fill in the form.
//!
//! The agent proposes; the user sees all of it (when it runs, the check's
//! exact command, the prompt, what its runs may do without asking) and
//! approves or denies. Nothing is saved before that, and the approval can't
//! be skipped by an approval mode. An automation with a check or
//! pre-approved tools keeps working unattended with the user's logins, so
//! only the desktop may approve it, as only the desktop may make one by
//! hand. The workspace is the session's own, never an argument.

use super::*;

pub const CREATE_AUTOMATION_TOOL: &str = "agenthost__create_automation";

pub(super) fn create_automation_def() -> Value {
    json!({
        "name": CREATE_AUTOMATION_TOOL,
        "description": format!(
            "[AgentOS] Set up an automation for the user: a saved prompt that starts a new agent session in this workspace on a \
             schedule (or only when the user presses Run Now). Use it when the user asks for something to happen regularly or \
             unattended (\"every morning…\", \"keep an eye on…\", \"whenever CI breaks…\"). The user sees everything you pass and \
             approves or denies it; nothing is saved until they approve, and they can change it afterwards under Automations.\n\
             \n\
             `check` makes a schedule cheap. It is a shell command the user's computer runs first each time (sh -c, in the \
             workspace's folder, as the user with their logins such as gh, outside the sandbox, no agent involved). If it prints \
             nothing, there is nothing to do and no session starts. If it prints something, a session starts and gets that output \
             (where the prompt says {field}, or after the prompt). A non-zero exit means the check itself failed. Give a check \
             whenever the automation only has work some of the time, and then schedule it as often as the user would want to \
             know (every 5 or 15 minutes is fine). Write it to print only what the agent needs (ids, URLs, the failing lines), \
             to print nothing when all is well, and to be read-only. It must call programs on the user's PATH (gh, git, curl, jq), \
             never a script or build file from the repository: it runs outside the sandbox, and a later session could change those. By default the same output does not start a second run, so \
             something that stays broken is looked at once. Example, a session only when the latest CI run on main failed:\n\
             gh run list --branch main --limit 1 --json databaseId,conclusion,url --jq '.[] | select(.conclusion==\"failure\") | \"\\(.databaseId) \\(.url)\"'\n\
             Try the command first if you can, and say in `reason` if you could not.\n\
             \n\
             Write `prompt` for an agent that starts with no memory of this conversation: say what to look at, what to do, and \
             what to leave alone or report. Before calling, settle with the user anything that is really open (how often, what \
             to do when it finds something); don't ask about what you can work out from the repository.",
            field = CHECK_OUTPUT_FIELD
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "A short name, e.g. \"Fix failing CI\"."},
                "prompt": {"type": "string", "description": "What each run is asked."},
                "schedule": {"type": "string", "description": "A five-field cron expression in the user's local time (minute hour day-of-month month day-of-week), e.g. \"*/5 * * * *\" or \"0 9 * * 1-5\", or @hourly, @daily, @weekly, @monthly. Leave out for an automation that only runs when the user presses Run Now."},
                "check": {"type": "string", "description": "The shell command asked first (see above). Leave out to start a session every time."},
                "check_timeout_seconds": {"type": "integer", "minimum": 1, "maximum": MAX_CHECK_SECONDS, "description": format!("How long the check may take (default {DEFAULT_CHECK_SECONDS}).")},
                "rerun_on_same_output": {"type": "boolean", "description": "Start a run every time the check prints something, even the same thing as last time (default false)."},
                "auto_approve": {"type": "array", "items": {"type": "string", "enum": AUTO_APPROVABLE}, "description": "What its runs may do without asking the user each time: push their own branch (git_push), open a pull request (create_pull_request). Only when the user wants it to work unattended."},
                "max_minutes": {"type": "integer", "minimum": 1, "maximum": crate::automations::MAX_MAX_MINUTES, "description": format!("A run still going after this long is stopped (default {}).", crate::automations::DEFAULT_MAX_MINUTES)},
                "reason": {"type": "string", "description": "One or two sentences for the user: what this will do for them, and anything you could not verify."}
            },
            "required": ["name", "prompt", "reason"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false, "title": "Set up an automation"}
    })
}

/// What the user is shown, in words.
fn describe(a: &Automation, agent: &str) -> String {
    let mut lines = vec![];
    lines.push(match (&a.trigger, &a.schedule_text) {
        (AutomationTrigger::Schedule { cron }, Some(text)) => format!("When: {text} ({cron})"),
        (AutomationTrigger::Schedule { cron }, None) => format!("When: {cron}"),
        _ => "When: only when you press Run Now".to_string(),
    });
    match &a.check {
        Some(c) => {
            lines.push("First: the check below. A session starts only when it prints something.".into());
            if !c.only_when_changed {
                lines.push("Again each time it prints something, even the same thing.".into());
            }
        }
        None if matches!(a.trigger, AutomationTrigger::Schedule { .. }) => lines.push("Starts a session every time.".into()),
        None => {}
    }
    lines.push(format!("Agent: {agent}"));
    let may: Vec<&str> = a
        .auto_approve
        .iter()
        .map(|t| match t.as_str() {
            "git_push" => "push its own branch",
            "create_pull_request" => "open pull requests",
            other => other,
        })
        .collect();
    if !may.is_empty() {
        lines.push(format!("Without asking, its runs may: {}", may.join(", ")));
    }
    lines.push(format!("A run is stopped after {} minutes.", a.max_minutes));
    lines.push(String::new());
    lines.push("Each run is asked:".into());
    lines.push(a.prompt.trim().to_string());
    lines.join("\n")
}

impl Gateway {
    pub(super) async fn create_automation(self: &Arc<Self>, session_id: &str, args: Value) -> Value {
        let call_id = new_id("mcp");
        let tool = "create_automation";
        let base = json!({
            "tool_call_id": call_id, "name": tool, "exposed_name": CREATE_AUTOMATION_TOOL, "arguments": args,
            "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
            "tool_kind": ToolKind::Write, "policy": ToolPolicy::Ask
        });
        let _ = self.ctx.append(session_id, EventType::ToolCall, base);
        let finish = |status: &str, output: &str| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                json!({"tool_call_id": call_id, "name": tool, "status": status, "output": out, "truncated": truncated, "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID}),
            );
        };
        let fail = |why: &str| {
            finish("failed", why);
            text_result(&format!("AgentOS: {why}"), true)
        };
        if self.rate_limited(session_id) {
            return fail("too many calls this minute; try again shortly");
        }
        let Some(automations) = self.automations.get() else {
            return fail("automations are not available on this host");
        };
        let Ok(Some(session)) = self.ctx.store.session_get(session_id) else {
            return fail("no such session");
        };
        if session.automation_id.is_some() {
            // Nobody may be watching, and its input may come from outside.
            return fail("a run of an automation can't set up automations; say what you would set up in your reply instead");
        }
        let s = |k: &str| args[k].as_str().unwrap_or_default().trim().to_string();
        let check = Some(s("check")).filter(|c| !c.is_empty()).map(|command| AutomationCheck {
            command,
            timeout_seconds: args["check_timeout_seconds"].as_u64().map_or(DEFAULT_CHECK_SECONDS, |n| n.min(u32::MAX as u64) as u32),
            only_when_changed: args["rerun_on_same_output"] != true,
        });
        let auto_approve: Vec<String> = args["auto_approve"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let params = AutomationCreateParams {
            name: s("name"),
            workspace_id: session.workspace_id.clone(),
            agent: session.agent,
            profile_id: session.profile_id.clone(),
            prompt: s("prompt"),
            trigger: match s("schedule") {
                cron if cron.is_empty() => AutomationTrigger::Manual,
                cron => AutomationTrigger::Schedule { cron },
            },
            auto_approve,
            max_minutes: args["max_minutes"].as_u64().map(|n| n.min(u32::MAX as u64) as u32),
            enabled: true,
            webhook_secret: None,
            check,
        };
        // Checked as the desktop would make it: the approval is what decides
        // who may agree to it.
        let preview = match automations.preview(&params, true) {
            Ok(a) => a,
            Err(e) => return fail(&e.message),
        };
        let desktop_only = preview.check.is_some() || !preview.auto_approve.is_empty();
        let profile = session.profile_id.as_deref().and_then(|id| self.ctx.store.profile_get(id).ok().flatten());
        let agent = match profile {
            Some(p) => format!("{} · {}", session.agent.display_name(), p.name),
            None => session.agent.display_name().to_string(),
        };
        let mut note = "It starts agent sessions in this workspace without you there. You can change it, turn it off or delete it under Automations.".to_string();
        if preview.check.is_some() {
            note = format!("The check runs on this computer as you, outside the sandbox, with your logins, every time the schedule fires. Approve only a command you understand, and not one that runs a script from the project (sessions can change those). {note}");
        }
        if desktop_only {
            note.push_str(" Because it has a check or may act without asking, it can only be approved on the desktop.");
        }
        let shown = json!({
            "command": preview.check.as_ref().map(|c| c.command.clone()).unwrap_or_default(),
            "details": describe(&preview, &agent),
            "details_label": "Automation",
            "reason": s("reason"),
            "runs": if preview.check.is_some() { "its check runs on this computer, as you, outside the sandbox" } else { "in new sessions, in the sandbox" },
            "approve_label": "Create Automation",
            "ask_title": "Create an Automation?",
            "note": note,
            "desktop_only": desktop_only,
            "automation": preview,
        });
        let summary = format!("Create the automation \u{201c}{}\u{201d}", crate::util::truncate(&params.name, 80).0);
        let decision = self.await_approval(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", tool, &shown, Some(summary)).await;
        self.ctx.audit.log(
            "automation.proposed",
            json!({"session_id": session_id, "name": params.name, "decision": decision, "desktop_only": desktop_only}),
        );
        if decision != ApprovalDecision::Approve {
            finish("denied", "the user did not approve this automation");
            return text_result("The user did not approve this automation. Ask what they would change before proposing it again.", true);
        }
        match automations.create(params, true) {
            Ok(a) => {
                let when = a.schedule_text.clone().map(|t| format!("It runs: {t}.")).unwrap_or_else(|| "It runs when the user presses Run Now.".into());
                let out = format!("Created the automation \u{201c}{}\u{201d} ({}). {when} The user can change it under Automations.", a.name, a.automation_id);
                finish("completed", &out);
                text_result(&out, false)
            }
            Err(e) => fail(&e.message),
        }
    }
}
