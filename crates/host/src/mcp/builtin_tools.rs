//! Built-in host tools: git push/fetch, pull requests, run_command, and install_tool.

use super::*;

/// The definition of `agenthost__create_pull_request`.
fn pr_tool_def() -> Value {
    json!({
        "name": PR_TOOL,
        "description": "[AgentOS] Open a GitHub pull request with the user's own GitHub CLI login, which your sandbox can't read \
             (so `gh pr create` inside it fails). The user sees the title and description and approves or denies it. \
             Push the branch first (agenthost__git_push).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string", "description": "One-line title."},
                "body": {"type": "string", "description": "The description, in Markdown."},
                "base": {"type": "string", "description": "The branch to merge into (optional; the repository's default branch)."},
                "head": {"type": "string", "description": "The branch with the changes (optional; the branch checked out in this session's folder)."},
                "draft": {"type": "boolean", "description": "Open it as a draft."},
                "repo": {"type": "string", "description": "The repository, as a folder inside this session's folder (optional; the session's folder). Only when the session's folder holds repositories rather than being one."},
                "reason": {"type": "string", "description": "One sentence for the user: why open it now."}
            },
            "required": ["title", "body"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": true, "title": "Open a pull request as the user"}
    })
}

/// The definition of `agenthost__run_command`.
fn run_command_def() -> Value {
    json!({
        "name": RUN_COMMAND_TOOL,
        "description": "[AgentOS] Run a command-line program on the user's computer as the user, outside your sandbox, in this session's folder, \
             with the user's own logins (GitHub CLI, cloud and deploy CLIs, keyring), which your sandbox can't read. Use it when a command \
             fails in the sandbox for want of the user's credentials or network, e.g. `gh pr edit`, `gh pr comment`, `gh issue create`, `gh api`. \
             The user sees the exact command and approves or denies it; nothing runs until they approve (unless they let that command run \
             without asking). No shell: give the program and its arguments as a list; pipes, redirects and `$(…)` aren't read. Pass long text \
             (a description) on stdin, e.g. [\"gh\", \"pr\", \"edit\", \"6\", \"--body-file\", \"-\"]. Nothing prompts; 10-minute limit. \
             For pushing, fetching and opening pull requests prefer agenthost__git_push, agenthost__git_fetch and agenthost__create_pull_request.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": {"type": "array", "items": {"type": "string"}, "minItems": 1, "description": "The program (a name on the user's PATH, no path) and its arguments, e.g. [\"gh\", \"pr\", \"edit\", \"6\", \"--title\", \"New title\"]."},
                "stdin": {"type": "string", "description": "Text for the program's standard input (optional)."},
                "reason": {"type": "string", "description": "One sentence for the user: what this does and why."}
            },
            "required": ["command", "reason"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": true, "openWorldHint": true, "title": "Run a command as the user"}
    })
}

/// The definitions of `agenthost__git_push` and `agenthost__git_fetch`.
fn git_tools() -> Vec<Value> {
    vec![
        json!({
            "name": GIT_PUSH_TOOL,
            "description": "[AgentOS] Push a branch of this session's repository with the user's own git credentials, which your sandbox can't read \
                 (so `git push` inside it fails). The user sees the exact command and approves or denies it; nothing runs until they approve. \
                 Commit first. Only remotes the repository already has; branch names only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "branch": {"type": "string", "description": "The local branch to push (optional; the branch checked out in this session's folder)."},
                    "remote": {"type": "string", "description": "A remote the repository has (optional; the branch's upstream, else origin)."},
                    "remote_branch": {"type": "string", "description": "The branch name on the remote (optional; the same name)."},
                    "set_upstream": {"type": "boolean", "description": "Track the pushed branch (git push --set-upstream)."},
                    "force_with_lease": {"type": "boolean", "description": "Replace the remote branch if nobody else pushed to it (git push --force-with-lease). Only when the user asked for it."},
                    "repo": {"type": "string", "description": "The repository, as a folder inside this session's folder (optional; the session's folder). Only when the session's folder holds repositories rather than being one."},
                    "reason": {"type": "string", "description": "One sentence for the user: what this push is."}
                },
                "required": ["reason"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": true, "openWorldHint": true, "title": "Push with the user's credentials"}
        }),
        json!({
            "name": GIT_FETCH_TOOL,
            "description": "[AgentOS] Fetch from a remote of this session's repository with the user's own git credentials (git fetch <remote>), \
                 which your sandbox can't read. Runs without asking; it changes nothing on the remote. Merge or rebase yourself afterwards.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "remote": {"type": "string", "description": "A remote the repository has (optional; origin)."},
                    "repo": {"type": "string", "description": "The repository, as a folder inside this session's folder (optional; the session's folder). Only when the session's folder holds repositories rather than being one."}
                }
            },
            "annotations": {"readOnlyHint": true, "openWorldHint": true, "title": "Fetch with the user's credentials"}
        }),
    ]
}

/// Fallback built-in tool list when no running `Gateway` is attached.
pub(super) fn default_builtin_tool_defs(include_browser: bool, include_memory: bool) -> Vec<Value> {
    let mut tools = git_tools();
    tools.push(run_command_def());
    tools.push(file_tools::send_file_def());
    tools.push(decision_tools::ask_decision_def());
    tools.push(automation_tools::create_automation_def());
    if include_browser {
        tools.extend(browser_tool_defs());
    }
    tools.push(pr_tool_def());
    if include_memory {
        tools.extend(memory_tools::memory_tool_defs());
    }
    tools
}

impl Gateway {
    /// The host's own tools, as listed to agents.
    pub(super) fn builtin_tools(&self) -> Vec<Value> {
        let mut tools = git_tools();
        tools.push(run_command_def());
        tools.push(file_tools::send_file_def());
        tools.push(decision_tools::ask_decision_def());
        if self.automations.get().is_some() {
            tools.push(automation_tools::create_automation_def());
        }
        if self.browsers.support().available {
            tools.extend(browser_tool_defs());
        }
        if crate::installer::find("gh", self.ctx.cfg.install_bin_dir.as_deref()).is_some() {
            tools.push(pr_tool_def());
        }
        let found = crate::installer::available(self.ctx.cfg.install_bin_dir.as_deref());
        if found.is_empty() {
            return tools;
        }
        let names: Vec<&str> = found.iter().map(|m| m.name()).collect();
        tools.push(json!({
            "name": INSTALL_TOOL,
            "description": format!(
                "[AgentOS] Install a command-line tool on the user's computer, outside your sandbox, so the user (and later sessions) can run it. \
                 The user sees the exact command and approves or denies it on their desktop or phone; nothing runs until they approve. \
                 Use it when the user asks for a tool to be installed for them. For a helper only you need while working, install it yourself \
                 instead (npm install -g, pipx install, uv tool install, cargo install, go install): inside the sandbox those go to a shared \
                 tools folder that later sessions can use, without asking. Package managers on this computer: {}.",
                names.join(", ")
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "manager": {"type": "string", "enum": names, "description": "The package manager to install with."},
                    "package": {"type": "string", "description": "The package's registry name only, e.g. agent-desktop, @scope/name, ripgrep, github.com/owner/repo/cmd/tool. No URLs, paths or flags."},
                    "version": {"type": "string", "description": "An exact version, e.g. 1.3.1 (optional; latest when left out)."},
                    "reason": {"type": "string", "description": "One sentence for the user: why install it."}
                },
                "required": ["manager", "package", "reason"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": true, "openWorldHint": true, "title": "Install a tool on this computer"}
        }));
        tools
    }

    /// The folder a session's git commands run in: its worktree, or its
    /// workspace.
    pub(super) fn session_git_dir(&self, session_id: &str) -> Option<std::path::PathBuf> {
        let s = self.ctx.store.session_get(session_id).ok()??;
        if let Some(w) = &s.worktree {
            return Some(std::path::PathBuf::from(&w.path));
        }
        let ws = self.ctx.store.workspace_get(&s.workspace_id).ok()??;
        Some(std::path::PathBuf::from(ws.path))
    }

    /// The protected worktree the host made for this session, if it has one:
    /// the only repository whose config the session's sandbox cannot write.
    pub(super) fn session_worktree_dir(&self, session_id: &str) -> Option<std::path::PathBuf> {
        let s = self.ctx.store.session_get(session_id).ok()??;
        s.worktree.map(|w| std::path::PathBuf::from(w.path))
    }

    /// Remember the pull request a command's output links to as the
    /// session's, and tell the clients (the session list shows its number).
    /// `opened`: the command just opened it, so it is open; otherwise its
    /// state waits for the next check ([`crate::prstate`]).
    fn record_pull_request(&self, session_id: &str, output: &str, opened: bool) {
        let Some(mut pr) = agenthost_proto::SessionPullRequest::find_in(output) else { return };
        if opened {
            pr.state = Some(agenthost_proto::PullRequestState::Open);
        }
        match self.ctx.store.session_get(session_id) {
            Ok(Some(s)) if s.pull_request.as_ref().map(|p| &p.url) != Some(&pr.url) => {}
            _ => return,
        }
        if let Ok(true) = self.ctx.store.session_set_pull_request(session_id, &pr) {
            if let Ok(Some(s)) = self.ctx.store.session_get(session_id) {
                self.ctx.bus.publish(BusMsg::SessionChanged(s));
            }
        }
    }

    /// `agenthost__create_pull_request`: the title and description shown,
    /// approved, then `gh pr create` as the user.
    pub(super) async fn pr_tool(self: &Arc<Self>, session_id: &str, args: Value) -> Value {
        let call_id = new_id("mcp");
        let tool = "create_pull_request";
        let s = |k: &str| args[k].as_str().map(str::to_string);
        let base = json!({
            "tool_call_id": call_id, "name": tool, "exposed_name": PR_TOOL, "arguments": args,
            "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
            "tool_kind": ToolKind::Write, "policy": ToolPolicy::Ask
        });
        let _ = self.ctx.append(session_id, EventType::ToolCall, base);
        let by_mode = AtomicBool::new(false);
        let finish = |status: &str, output: &str| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                marked(json!({"tool_call_id": call_id, "name": tool, "status": status, "output": out, "truncated": truncated, "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID}), &by_mode),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached");
            return text_result("AgentOS: too many calls this minute; try again shortly", true);
        }
        let Some(program) = crate::installer::find("gh", self.ctx.cfg.install_bin_dir.as_deref()) else {
            finish("failed", "the GitHub CLI (gh) is not installed on this computer");
            return text_result("AgentOS: the GitHub CLI (gh) is not installed on the user's computer", true);
        };
        let Some(dir) = self.session_git_dir(session_id) else {
            finish("failed", "no such session");
            return text_result("AgentOS: this session's folder is unknown", true);
        };
        let dir = match crate::gitremote::repo_dir(&dir, args["repo"].as_str()).await {
            Ok(d) => d,
            Err(e) => {
                finish("failed", &e);
                return text_result(&format!("AgentOS: {e}"), true);
            }
        };
        let plan = crate::gitremote::plan_pr(
            &dir,
            &program,
            &s("title").unwrap_or_default(),
            &s("body").unwrap_or_default(),
            s("base").as_deref(),
            s("head").as_deref(),
            args["draft"].as_bool().unwrap_or(false),
        )
        .await;
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                finish("failed", &e);
                return text_result(&format!("AgentOS: {e}"), true);
            }
        };
        let (details, _) = truncate(&plan.body, 4000);
        let shown = json!({
            "command": plan.command(),
            "title": plan.title,
            "base": plan.base,
            "head": plan.head,
            "draft": plan.draft,
            "details": details,
            "reason": s("reason").unwrap_or_default(),
            "runs": "on this computer, as you, outside the sandbox",
            "approve_label": "Open Pull Request",
            "ask_title": "Open a Pull Request?",
            "note": "Posts to GitHub as you, with your GitHub CLI login. Push the branch first.",
        });
        // Settings can let pull requests open without asking, and so can the
        // automation this session is a run of — for the run's own branch
        // only, as with a push: the agent can create any other branch, and a
        // pull request from one is a push of the agent's choosing by proxy.
        let own_branch = self
            .ctx
            .store
            .session_get(session_id)
            .ok()
            .flatten()
            .and_then(|s| s.worktree)
            .is_some_and(|w| plan.head == w.branch);
        let by_automation = self.automation_allows(session_id, tool).filter(|_| own_branch);
        let mut auto = self.builtin_policy(tool) == ToolPolicy::Auto || by_automation.is_some();
        if !auto && self.mode_allows(session_id, Asked::PullRequest) {
            by_mode.store(true, Ordering::Relaxed);
            auto = true;
        }
        let decision = if auto {
            ApprovalDecision::Approve
        } else {
            self.await_approval(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", tool, &shown, Some(plan.summary()))
                .await
        };
        self.ctx.audit.log(
            "pr.decision",
            json!({"session_id": session_id, "command": plan.command(), "dir": plan.dir, "decision": decision, "auto": auto, "automation_id": by_automation, "by_mode": by_mode.load(Ordering::Relaxed)}),
        );
        if decision != ApprovalDecision::Approve {
            finish("denied", "the user denied this pull request");
            return text_result("The user denied this pull request.", true);
        }
        let out = crate::gitremote::run_pr(&plan).await;
        self.ctx.audit.log(
            "pr.done",
            json!({"session_id": session_id, "command": plan.command(), "dir": plan.dir, "ok": out.ok}),
        );
        let output = if out.output.is_empty() { "(no output)".to_string() } else { out.output.clone() };
        finish(if out.ok { "completed" } else { "failed" }, &format!("$ {}\n{output}", plan.command()));
        // Also when it failed because the branch already has one: it names it.
        self.record_pull_request(session_id, &out.output, out.ok);
        if out.ok {
            text_result(&format!("Opened the pull request with the user's GitHub CLI:\n{output}"), false)
        } else {
            text_result(&format!("`gh pr create` failed:\n{output}"), true)
        }
    }

    /// `agenthost__git_push` (asks first) and `agenthost__git_fetch` (doesn't).
    pub(super) async fn git_tool(self: &Arc<Self>, session_id: &str, push: bool, args: Value) -> Value {
        let call_id = new_id("mcp");
        let tool = if push { "git_push" } else { "git_fetch" };
        let exposed = if push { GIT_PUSH_TOOL } else { GIT_FETCH_TOOL };
        let s = |k: &str| args[k].as_str().map(str::to_string);
        let base = json!({
            "tool_call_id": call_id, "name": tool, "exposed_name": exposed, "arguments": args,
            "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
            "tool_kind": if push { ToolKind::Write } else { ToolKind::Read },
            "policy": if push { ToolPolicy::Ask } else { ToolPolicy::Auto }
        });
        let _ = self.ctx.append(session_id, EventType::ToolCall, base);
        let by_mode = AtomicBool::new(false);
        let finish = |status: &str, output: &str| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                marked(json!({"tool_call_id": call_id, "name": tool, "status": status, "output": out, "truncated": truncated, "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID}), &by_mode),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached");
            return text_result("AgentOS: too many calls this minute; try again shortly", true);
        }
        let Some(dir) = self.session_git_dir(session_id) else {
            finish("failed", "no such session");
            return text_result("AgentOS: this session's folder is unknown", true);
        };
        let dir = match crate::gitremote::repo_dir(&dir, args["repo"].as_str()).await {
            Ok(d) => d,
            Err(e) => {
                finish("failed", &e);
                return text_result(&format!("AgentOS: {e}"), true);
            }
        };
        let plan = if push {
            crate::gitremote::plan_push(
                &dir,
                s("remote").as_deref(),
                s("branch").as_deref(),
                s("remote_branch").as_deref(),
                args["force_with_lease"].as_bool().unwrap_or(false),
                args["set_upstream"].as_bool().unwrap_or(false),
            )
            .await
        } else {
            crate::gitremote::plan_fetch(&dir, s("remote").as_deref()).await
        };
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                finish("failed", &e);
                return text_result(&format!("AgentOS: {e}"), true);
            }
        };
        // A fetch runs without asking only when the agent can't choose what
        // git runs: its repository's config is the protected worktree's.
        let protected = crate::gitremote::config_is_protected(
            &plan.dir,
            self.session_worktree_dir(session_id).as_deref(),
        )
        .await;
        // The connection is yours to set up, not the repository's: a proxy
        // or an unchecked certificate in a config the sandbox can write
        // would carry the push, and your login, somewhere the approval
        // doesn't name. Refused before anyone is asked.
        if let Err(e) = crate::gitremote::check_connection(&plan.dir, protected).await {
            self.ctx.audit.log(
                "git.refused",
                json!({"session_id": session_id, "command": plan.command(), "url": plan.url, "dir": plan.dir, "protected": protected, "why": e}),
            );
            finish("failed", &e);
            return text_result(&format!("AgentOS: {e}"), true);
        }
        if push {
            let reason = s("reason").unwrap_or_default();
            let mut note = "Uses your git credentials. Nothing from the repository runs (its hooks are skipped).".to_string();
            if plan.force {
                note = format!("Replaces the remote branch if nobody else pushed to it since your last fetch. {note}");
            }
            let shown = json!({
                "command": plan.command(),
                "remote": plan.remote,
                // Where it really goes: `insteadOf` in the repository's config
                // can point an approved "push to origin" somewhere else.
                "url": plan.url,
                "branch": plan.branch,
                "force": plan.force,
                "reason": reason,
                "runs": "on this computer, as you, outside the sandbox",
                "approve_label": if plan.force { "Force-Push" } else { "Push" },
                "ask_title": "Push?",
                "note": note,
            });
            // Settings can let pushes run without asking; so can an
            // automation, for its run's own branch. A force-push always asks.
            let own_branch = self
                .ctx
                .store
                .session_get(session_id)
                .ok()
                .flatten()
                .and_then(|s| s.worktree)
                .is_some_and(|w| plan.branch.as_deref() == Some(w.branch.as_str()));
            let by_automation = self.automation_allows(session_id, tool).filter(|_| own_branch);
            let mut auto = !plan.force && (self.builtin_policy(tool) == ToolPolicy::Auto || by_automation.is_some());
            if !auto && self.mode_allows(session_id, Asked::Push { force: plan.force }) {
                by_mode.store(true, Ordering::Relaxed);
                auto = true;
            }
            let decision = if auto {
                ApprovalDecision::Approve
            } else {
                self.await_approval(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", tool, &shown, Some(plan.summary()))
                    .await
            };
            self.ctx.audit.log(
                "git.decision",
                json!({"session_id": session_id, "command": plan.command(), "url": plan.url, "dir": plan.dir, "decision": decision, "auto": auto, "automation_id": by_automation, "protected": protected, "by_mode": by_mode.load(Ordering::Relaxed)}),
            );
            if decision != ApprovalDecision::Approve {
                finish("denied", "the user denied this push");
                return text_result("The user denied this push.", true);
            }
        } else if !protected {
            // This repository's config is the agent's to write, so what git
            // does here is the agent's choice as much as ours: ask.
            let shown = json!({
                "command": plan.command(),
                "remote": plan.remote,
                "url": plan.url,
                "reason": s("reason").unwrap_or_default(),
                "runs": "on this computer, as you, outside the sandbox",
                "approve_label": "Fetch",
                "ask_title": "Fetch?",
                "note": "This folder's git settings can be changed from inside the sandbox, so the host asks before \
                         running git here. Check where it fetches from.",
            });
            let decision = if self.mode_allows(session_id, Asked::Fetch) {
                by_mode.store(true, Ordering::Relaxed);
                ApprovalDecision::Approve
            } else {
                self.await_approval(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", tool, &shown, Some(plan.summary()))
                    .await
            };
            self.ctx.audit.log(
                "git.decision",
                json!({"session_id": session_id, "command": plan.command(), "url": plan.url, "dir": plan.dir, "decision": decision, "auto": false, "protected": false, "by_mode": by_mode.load(Ordering::Relaxed)}),
            );
            if decision != ApprovalDecision::Approve {
                finish("denied", "the user denied this fetch");
                return text_result("The user denied this fetch.", true);
            }
        }
        // And looked at again now that the answer is in: an approval can
        // wait for minutes, and the sandbox could write those settings all
        // that time.
        if let Err(e) = crate::gitremote::check_connection(&plan.dir, protected).await {
            self.ctx.audit.log(
                "git.refused",
                json!({"session_id": session_id, "command": plan.command(), "url": plan.url, "dir": plan.dir, "protected": protected, "why": e}),
            );
            finish("failed", &e);
            return text_result(&format!("AgentOS: {e}"), true);
        }
        let out = crate::gitremote::run(&plan).await;
        self.ctx.audit.log(
            "git.done",
            json!({"session_id": session_id, "command": plan.command(), "url": plan.url, "dir": plan.dir, "ok": out.ok}),
        );
        let output = if out.output.is_empty() { "(no output)".to_string() } else { out.output.clone() };
        finish(if out.ok { "completed" } else { "failed" }, &format!("$ {}\n{output}", plan.command()));
        if out.ok {
            text_result(&format!("Ran `{}` with the user's credentials:\n{output}", plan.command()), false)
        } else {
            text_result(&format!("`{}` failed:\n{output}", plan.command()), true)
        }
    }

    /// Folders a session can write: programs there never run outside the sandbox.
    pub(super) fn session_writable_dirs(&self) -> Vec<std::path::PathBuf> {
        let c = &self.ctx.cfg;
        vec![c.session_tools_dir(), c.worktrees_dir(), c.scratch_dir()]
    }

    /// `agenthost__run_command`: show the exact command, ask (unless the user
    /// let it run), run it as the user in the session's folder.
    pub(super) async fn run_command(self: &Arc<Self>, session_id: &str, args: Value) -> Value {
        let call_id = new_id("mcp");
        let tool = "run_command";
        let argv: Option<Vec<String>> = match &args["command"] {
            Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string)).collect(),
            _ => None,
        };
        let stdin = args["stdin"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let reason = args["reason"].as_str().unwrap_or_default().trim().to_string();
        let rule = argv.as_deref().and_then(|a| self.allowed_commands().into_iter().find(|r| crate::hostcmd::matches(r, a)));
        let dir = self.session_git_dir(session_id);
        // An allowed command that names a file outside the session's folder still asks.
        let outside = match (&argv, &dir) {
            (Some(a), Some(d)) => crate::hostcmd::outside_file(d, a),
            _ => None,
        };
        let rule = rule.filter(|_| outside.is_none());
        let base = json!({
            "tool_call_id": call_id, "name": tool, "exposed_name": RUN_COMMAND_TOOL, "arguments": args,
            "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
            "tool_kind": ToolKind::Write, "policy": if rule.is_some() { ToolPolicy::Auto } else { ToolPolicy::Ask }
        });
        let _ = self.ctx.append(session_id, EventType::ToolCall, base);
        let by_mode = AtomicBool::new(false);
        let finish = |status: &str, output: &str| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                marked(json!({"tool_call_id": call_id, "name": tool, "status": status, "output": out, "truncated": truncated, "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID}), &by_mode),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached");
            return text_result("AgentOS: too many calls this minute; try again shortly", true);
        }
        let Some(argv) = argv else {
            let e = "give `command` as a list of strings: the program, then its arguments";
            finish("failed", e);
            return text_result(&format!("AgentOS: {e}"), true);
        };
        let Some(dir) = dir else {
            finish("failed", "no such session");
            return text_result("AgentOS: this session's folder is unknown", true);
        };
        let plan = crate::hostcmd::plan(
            &dir,
            &argv,
            stdin.as_deref(),
            self.ctx.cfg.install_bin_dir.as_deref(),
            &[self.session_writable_dirs(), vec![dir.clone()]].concat(),
        );
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                finish("failed", &e);
                return text_result(&format!("AgentOS: {e}"), true);
            }
        };
        let decision = if rule.is_some() {
            ApprovalDecision::Approve
        } else if self.mode_allows(session_id, Asked::Command { secrets: crate::hostcmd::touches_secrets(&plan.argv) }) {
            by_mode.store(true, Ordering::Relaxed);
            ApprovalDecision::Approve
        } else {
            let input = plan.stdin.as_deref().unwrap_or_default();
            let (mut details, cut) = truncate(input, 4000);
            if cut {
                details.push_str(&format!("\n[… {} more bytes not shown]", input.len() - details.len()));
            }
            let offer = plan.rule();
            let mut note = "Runs with your logins and your access to files, in this session's folder; its output goes back to the agent. Run only what you expected.".to_string();
            if let Some(a) = &outside {
                note = format!("Names a file outside this session's folder ({a}). {note}");
            }
            let shown = json!({
                "command": plan.command(),
                "argv": plan.argv,
                "details": details,
                "details_label": "Input",
                "reason": reason,
                "runs": "on this computer, as you, outside the sandbox",
                "approve_label": "Run",
                "ask_title": "Run a Command?",
                "note": note,
                "outside_file": outside,
                "allow_rule": offer,
                "allow_rule_text": offer.as_deref().map(crate::hostcmd::display),
            });
            self.await_approval(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", tool, &shown, Some(plan.summary()))
                .await
        };
        self.ctx.audit.log(
            "command.decision",
            json!({"session_id": session_id, "argv": plan.argv, "dir": plan.dir, "decision": decision, "auto": rule, "by_mode": by_mode.load(Ordering::Relaxed)}),
        );
        if decision != ApprovalDecision::Approve {
            finish("denied", "the user denied this command");
            return text_result("The user denied this command.", true);
        }
        let out = crate::hostcmd::run(&plan).await;
        self.ctx.audit.log(
            "command.done",
            json!({"session_id": session_id, "argv": plan.argv, "dir": plan.dir, "ok": out.ok, "code": out.code}),
        );
        let output = if out.output.is_empty() { "(no output)".to_string() } else { out.output.clone() };
        finish(if out.ok { "completed" } else { "failed" }, &format!("$ {}\n{output}", plan.command()));
        // `gh pr create` run as a plain command opens one too.
        if plan.argv.iter().take(3).map(String::as_str).eq(["gh", "pr", "create"]) {
            self.record_pull_request(session_id, &out.output, out.ok);
        }
        if out.ok {
            text_result(&format!("Ran `{}` as the user, outside the sandbox:\n{output}", plan.command()), false)
        } else {
            let code = out.code.map(|c| format!(" (exit code {c})")).unwrap_or_default();
            text_result(&format!("`{}` failed{code}:\n{output}", plan.command()), true)
        }
    }

    /// `agenthost__install_tool`: check the request, ask the user, run it.
    pub(super) async fn install_tool(self: &Arc<Self>, session_id: &str, args: Value) -> Value {
        let call_id = new_id("mcp");
        let s = |k: &str| args[k].as_str().unwrap_or_default().to_string();
        let (manager, package, version, reason) = (s("manager"), s("package"), s("version"), s("reason"));
        let base = json!({
            "tool_call_id": call_id, "name": "install_tool", "exposed_name": INSTALL_TOOL, "arguments": args,
            "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID, "connector_name": "AgentOS",
            "tool_kind": ToolKind::Write, "policy": ToolPolicy::Ask
        });
        let _ = self.ctx.append(session_id, EventType::ToolCall, base);
        let by_mode = AtomicBool::new(false);
        let finish = |status: &str, output: &str| {
            let (out, truncated) = truncate(output, crate::session::TOOL_OUTPUT_LIMIT);
            let _ = self.ctx.append(
                session_id,
                EventType::ToolResult,
                marked(json!({"tool_call_id": call_id, "name": "install_tool", "status": status, "output": out, "truncated": truncated, "source": "mcp", "connector_id": BUILTIN_CONNECTOR_ID}), &by_mode),
            );
        };
        if self.rate_limited(session_id) {
            finish("failed", "rate limit reached");
            return text_result("AgentOS: too many calls this minute; try again shortly", true);
        }
        let version = Some(version.as_str()).filter(|v| !v.trim().is_empty());
        let plan = match crate::installer::plan(&manager, &package, version) {
            Ok(p) => p,
            Err(e) => {
                finish("failed", &e);
                return text_result(&format!("AgentOS: {e}"), true);
            }
        };
        let bin_dir = self.ctx.cfg.install_bin_dir.clone();
        if !crate::installer::available(bin_dir.as_deref()).contains(&plan.manager) {
            let e = format!("{} is not installed on this computer", plan.manager.name());
            finish("failed", &e);
            return text_result(&format!("AgentOS: {e}"), true);
        }
        // What the user sees and approves: the exact command, and why.
        let shown = json!({
            "command": plan.command(),
            "manager": plan.manager.name(),
            "package": plan.package,
            "version": plan.version,
            "reason": reason,
            "runs": "on this computer, as you, outside the sandbox",
            "approve_label": "Install",
            "ask_title": "Install a Tool?",
            "note": "The package manager may run the package's install scripts with your permissions. Install only what you expected.",
        });
        let decision = if self.mode_allows(session_id, Asked::Install) {
            by_mode.store(true, Ordering::Relaxed);
            ApprovalDecision::Approve
        } else {
            self.await_approval(session_id, BUILTIN_CONNECTOR_ID, "AgentOS", "install_tool", &shown, Some(plan.summary()))
                .await
        };
        self.ctx.audit.log(
            "install.decision",
            json!({"session_id": session_id, "command": plan.command(), "decision": decision, "by_mode": by_mode.load(Ordering::Relaxed)}),
        );
        if decision != ApprovalDecision::Approve {
            finish("denied", "the user denied this install");
            return text_result("The user denied this install.", true);
        }
        let _guard = self.install_lock.lock().await;
        let out = crate::installer::run(&plan, bin_dir.as_deref()).await;
        self.ctx.audit.log(
            "install.done",
            json!({"session_id": session_id, "command": plan.command(), "ok": out.ok}),
        );
        let output = if out.output.is_empty() { "(no output)".to_string() } else { out.output.clone() };
        finish(if out.ok { "completed" } else { "failed" }, &format!("$ {}\n{output}", plan.command()));
        if out.ok {
            text_result(
                &format!(
                    "Installed with `{}`. It is installed for the user, outside your sandbox. Output:\n{output}",
                    plan.command()
                ),
                false,
            )
        } else {
            text_result(&format!("The install failed (`{}`):\n{output}", plan.command()), true)
        }
    }
}
