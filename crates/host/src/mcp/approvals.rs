//! Tool approval policies, pending approval waiters, and approval-mode checks.

use super::*;

pub(super) struct Pending {
    pub(super) info: PendingApproval,
    /// Only an admin (the desktop) may say yes: what is asked for lasts
    /// beyond the session (`desktop_only` in the arguments).
    pub(super) desktop_only: bool,
    pub(super) tx: oneshot::Sender<(ApprovalDecision, String)>,
}

/// One wait in `await_approval`. Dropping it ends the wait, whether the user
/// answered or not: the request leaves the pending list, the transcript says
/// how it ended, and the session's count of waits goes down. Its drop is the
/// only way out, so a wait the agent abandons (it gave up on the call, or the
/// turn was cancelled, and the request future was dropped) cannot leave the
/// session showing "needs approval" with nothing left to approve.
struct ApprovalWait<'a> {
    gw: &'a Gateway,
    session_id: &'a str,
    approval_id: String,
    /// The decision and who made it; `None` while waiting.
    outcome: Option<(ApprovalDecision, String)>,
}

impl Drop for ApprovalWait<'_> {
    fn drop(&mut self) {
        self.gw.approvals.lock().unwrap().remove(&self.approval_id);
        let payload = match self.outcome.take() {
            Some((decision, device)) => json!({
                "approval_id": self.approval_id,
                "decision": decision,
                "timed_out": device == "timeout",
                "device": device,
            }),
            // The agent stopped waiting: nothing ran, and nobody denied it.
            None => json!({
                "approval_id": self.approval_id,
                "decision": ApprovalDecision::Deny,
                "device": "",
                "withdrawn": true,
            }),
        };
        let _ = self
            .gw
            .ctx
            .append(self.session_id, EventType::ApprovalResolved, payload);
        self.gw.set_waiting(self.session_id, -1);
    }
}

/// The host's own tools a user can let run without asking, with the words
/// Settings shows. Installing always asks: the package's scripts run as the
/// user.
const BUILTINS: &[(&str, &str, &str, bool)] = &[
    ("create_pull_request", "Open pull requests", "Opens a GitHub pull request with your GitHub CLI login.", true),
    ("git_push", "Push branches", "Pushes with your git credentials. A force-push always asks.", true),
    ("install_tool", "Install tools on this computer", "Runs a package manager as you, outside the sandbox. Always asks.", false),
    ("run_command", "Run commands as you", "Runs a program as you, outside the sandbox, with your logins. Asks, except for the commands you let run.", false),
    ("browser", "Use the browser", "Lets an agent use its workspace's browser, signed in to the sites you signed in to there. Asks once per session.", true),
    ("browser_recording", "Record the browser", "Lets an agent record its browser tab and send you the video, which your paired devices can play too. It shows whatever the tab shows. Records without asking unless you set it to ask.", true),
];

/// Built-in tools that run without asking until the user says otherwise.
const DEFAULT_AUTO: &[&str] = &["browser_recording"];

/// Settings keys: what still asks in Run everything (`StillAsk`), and
/// whether its warning was confirmed on this host.
pub const STILL_ASK_KEY: &str = "approval.still_ask";
pub const RUN_EVERYTHING_CONFIRMED_KEY: &str = "approval.run_everything_confirmed";

/// A call that asks, as the session's approval mode sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Asked {
    Connector,
    PullRequest,
    Push { force: bool },
    /// A fetch in a folder whose git settings the sandbox can change.
    Fetch,
    Command { secrets: bool },
    Install,
    Browser,
    Recording,
}

/// A `tool.result` payload, saying when the approval mode let it run.
pub(super) fn marked(mut v: Value, by_mode: &AtomicBool) -> Value {
    if by_mode.load(Ordering::Relaxed) {
        v["ran_without_asking"] = Value::Bool(true);
    }
    v
}

fn policy_key(name: &str) -> String {
    format!("builtin_policy.{name}")
}

/// Command prefixes `run_command` runs without asking.
const ALLOWED_COMMANDS_KEY: &str = "builtin_policy.run_command.allowed";


impl Gateway {
    /// Whether one of the host's own tools asks first (the default) or not.
    pub fn builtin_policy(&self, name: &str) -> ToolPolicy {
        let can_auto = BUILTINS.iter().any(|(n, _, _, a)| *n == name && *a);
        match self.ctx.store.setting_get::<ToolPolicy>(&policy_key(name)) {
            Ok(Some(ToolPolicy::Auto)) if can_auto => ToolPolicy::Auto,
            Ok(None) if can_auto && DEFAULT_AUTO.contains(&name) => ToolPolicy::Auto,
            _ => ToolPolicy::Ask,
        }
    }

    /// What still asks in Run everything.
    pub fn still_ask(&self) -> StillAsk {
        self.ctx.store.setting_get(STILL_ASK_KEY).ok().flatten().unwrap_or_default()
    }

    pub fn approval_settings(&self) -> ApprovalSettings {
        ApprovalSettings {
            still_ask: self.still_ask(),
            run_everything_confirmed: self.ctx.store.setting_get(RUN_EVERYTHING_CONFIRMED_KEY).ok().flatten().unwrap_or(false),
        }
    }

    /// Whether the session's approval mode lets this call run without
    /// asking. Never for a run of an automation: those ask as their
    /// automation says, and a webhook's input comes from outside.
    pub(super) fn mode_allows(&self, session_id: &str, what: Asked) -> bool {
        let Ok(Some(s)) = self.ctx.store.session_get(session_id) else { return false };
        if s.automation_id.is_some() {
            return false;
        }
        match s.approval_mode {
            ApprovalMode::Ask => false,
            ApprovalMode::AskLess => matches!(what, Asked::PullRequest | Asked::Push { force: false }),
            ApprovalMode::RunEverything => {
                let still = self.still_ask();
                match what {
                    Asked::Push { force: true } => !still.force_push,
                    Asked::Command { secrets: true } => !still.secrets,
                    Asked::Install => !still.install,
                    _ => true,
                }
            }
        }
    }

    pub fn builtin_list(&self) -> Vec<BuiltinTool> {
        BUILTINS
            .iter()
            .map(|(name, title, description, can_auto)| BuiltinTool {
                name: name.to_string(),
                title: title.to_string(),
                description: description.to_string(),
                policy: self.builtin_policy(name),
                can_auto: *can_auto,
                allowed: if *name == "run_command" { self.allowed_commands() } else { vec![] },
            })
            .collect()
    }

    /// The command prefixes the user let run without asking.
    pub fn allowed_commands(&self) -> Vec<Vec<String>> {
        let list: Vec<Vec<String>> = self.ctx.store.setting_get(ALLOWED_COMMANDS_KEY).ok().flatten().unwrap_or_default();
        // A prefix saved before the rules tightened no longer counts.
        list.into_iter().filter(|r| crate::hostcmd::rememberable(r)).collect()
    }

    /// Let a command prefix run without asking (`auto`), or ask again (`ask`).
    fn set_command_policy(&self, rule: &[String], policy: ToolPolicy) -> Result<(), String> {
        let mut list = self.allowed_commands();
        list.retain(|r| r != rule);
        match policy {
            ToolPolicy::Auto => {
                if !crate::hostcmd::rememberable(rule) {
                    return Err(format!(
                        "{} always asks: give a program and its subcommand (gh pr edit); shells, interpreters and build tools always ask",
                        crate::hostcmd::display(rule)
                    ));
                }
                list.push(rule.to_vec());
            }
            ToolPolicy::Ask => {}
            ToolPolicy::Disabled => return Err("commands can ask or run without asking".into()),
        }
        self.ctx.store.setting_set(ALLOWED_COMMANDS_KEY, &list).map_err(|e| e.to_string())?;
        self.ctx.audit.log("builtin.command_policy", json!({"command": rule, "policy": policy}));
        Ok(())
    }

    pub fn set_builtin_policy(&self, p: &BuiltinPolicyParams) -> Result<Vec<BuiltinTool>, String> {
        let Some((_, _, _, can_auto)) = BUILTINS.iter().find(|(n, ..)| *n == p.name) else {
            return Err(format!("no built-in tool {:?}", p.name));
        };
        if p.name == "run_command" {
            let Some(rule) = &p.command else {
                return Err("run_command asks unless you let a command run: name the command".into());
            };
            self.set_command_policy(rule, p.policy)?;
            return Ok(self.builtin_list());
        }
        match p.policy {
            ToolPolicy::Auto if !can_auto => return Err(format!("{} always asks", p.name)),
            ToolPolicy::Disabled => return Err("built-in tools can ask or run without asking".into()),
            _ => {}
        }
        self.ctx.store.setting_set(&policy_key(&p.name), &p.policy).map_err(|e| e.to_string())?;
        self.ctx.audit.log("builtin.policy", json!({"name": p.name, "policy": p.policy}));
        Ok(self.builtin_list())
    }
}

impl Gateway {
    pub(super) async fn await_approval(
        &self,
        session_id: &str,
        connector_id: &str,
        connector_name: &str,
        tool: &str,
        args: &Value,
        summary: Option<String>,
    ) -> ApprovalDecision {
        self.await_approval_by(session_id, connector_id, connector_name, tool, args, summary)
            .await
            .0
    }

    /// [`Self::await_approval`], and whether it was denied because nobody
    /// answered in time.
    pub(super) async fn await_approval_by(
        &self,
        session_id: &str,
        connector_id: &str,
        connector_name: &str,
        tool: &str,
        args: &Value,
        summary: Option<String>,
    ) -> (ApprovalDecision, bool) {
        let approval_id = new_id("apr");
        let now = now_ms();
        let info = PendingApproval {
            approval_id: approval_id.clone(),
            session_id: session_id.to_string(),
            connector_id: connector_id.to_string(),
            connector_name: connector_name.to_string(),
            tool: tool.to_string(),
            arguments: args.clone(),
            requested_at: now,
            expires_at: now + APPROVAL_TIMEOUT.as_millis() as i64,
            summary,
        };
        // Nobody may be watching an automation's run: give them longer.
        let timeout = if self.run_automation(session_id).is_some() {
            crate::automations::RUN_APPROVAL_TIMEOUT
        } else {
            APPROVAL_TIMEOUT
        };
        let info = PendingApproval { expires_at: now + timeout.as_millis() as i64, ..info };
        let (tx, rx) = oneshot::channel();
        self.approvals.lock().unwrap().insert(
            approval_id.clone(),
            Pending {
                info: info.clone(),
                desktop_only: args["desktop_only"] == true,
                tx,
            },
        );
        let _ = self.ctx.append(
            session_id,
            EventType::ApprovalRequested,
            serde_json::to_value(&info).unwrap(),
        );
        self.set_waiting(session_id, 1);
        let mut wait = ApprovalWait {
            gw: self,
            session_id,
            approval_id,
            outcome: None,
        };
        let (decision, device) = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(d)) => d,
            _ => (ApprovalDecision::Deny, "timeout".to_string()),
        };
        let timed_out = device == "timeout";
        wait.outcome = Some((decision, device));
        (decision, timed_out)
    }

    /// The automation a session is a run of.
    pub(super) fn run_automation(&self, session_id: &str) -> Option<Automation> {
        let aid = self.ctx.store.session_get(session_id).ok()??.automation_id?;
        Some(self.ctx.store.automation_get(&aid).ok()??.automation)
    }

    /// Whether the automation this session is a run of lets `tool` run
    /// without asking; returns the automation's id.
    pub(super) fn automation_allows(&self, session_id: &str, tool: &str) -> Option<String> {
        let a = self.run_automation(session_id)?;
        a.auto_approve.iter().any(|t| t == tool).then_some(a.automation_id)
    }

    pub(super) fn set_waiting(&self, session_id: &str, delta: i64) {
        let now_waiting = {
            let mut w = self.waiting.lock().unwrap();
            let n = w.entry(session_id.to_string()).or_insert(0);
            *n = (*n as i64 + delta).max(0) as usize;
            *n > 0
        };
        if let Some(s) = self.sessions.upgrade() {
            s.notify_approval(session_id, now_waiting);
        }
    }
}
