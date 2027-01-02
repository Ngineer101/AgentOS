//! Named scenes with sample data, for headless snapshots of every screen and state
//! (`agenthost-desktop --snap out.png --scene session`). Each renders in the look
//! `AGENTHOST_DESKTOP_LOOK` picks (macos or gnome).

use crate::model::{App, Conn, Menu, PairRemote, Pairing, Screen, Tab};
use agenthost_proto::*;
use serde_json::{json, Value};

/// Small service icons, as the host sends them (`data:image/png;base64,…`).
pub const ICON_LINEAR: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAeklEQVR42u2XwQkAIQwEU6kFWO415P3EE/GiyarIBvwpM/hYsiLVhPgk5JHeoOFdiVXwpsRq+EdiFzxLUGDmUTmWO1MCnvBhAW/4kAACrhZAwVUCSPivABquFrAKmgQ8fodBxCBiEDGI7gsi7oTXdINzqtkR5XRXPX8BH+WScw5ywDcAAAAASUVORK5CYII=";
pub const ICON_SENTRY: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAg0lEQVR42mNgQANmupH/aYkZ8AFaW47XEfSyHKsj6G05iiMGynK4I0YdQI4mXIDmDiAW0MQBpAKqOoBcQBUHEGs4uY4g2QHUVs9Aqu/JCTGqOYDcBDvqgOHjALonwgHPhoOiIBrwonhQVEaDojoeFA2S0TbhsOsbDJ6u2aDonA5U9xwA6lYz8RidE1wAAAAASUVORK5CYII=";
pub const ICON_STRIPE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAaElEQVR42u3Xyw0AIQhFUaqwQCuxc105iWRkfuEzwE1cc3bmAaBKq53zARX3cRIhdfwUIX18QWgdPxAJSMCvAbOYAJwoYFcMwFW+AXdjATzNF+BtPgBfy+84AfYB6sPExDQzMU615vkABXZ0G2LNeaEAAAAASUVORK5CYII=";

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// An event `at` ms after the session's first one (two minutes ago).
fn ev(sid: &str, seq: i64, at: i64, kind: EventType, payload: Value) -> Event {
    Event { session_id: sid.into(), seq, kind, payload, ts: now() - 120_000 + at }
}

fn skill_warnings() -> Vec<String> {
    vec![
        "Includes a script the agent can run, inside the sandbox: scripts/fill_form.py".into(),
        "Lets the agent use these tools without asking while it is in use: Bash(python:*), Read".into(),
        "Tells the agent to download or install software: pip install".into(),
    ]
}

/// Settings › Skills on a host that has them: one approved and on in a workspace, one on
/// everywhere, one changed since approval, one not approved (with scripts), one uninstalled.
fn skills(s: &mut App) {
    base(s);
    if let Some(i) = &mut s.info {
        i.protocol_version = 16;
    }
    s.settings = Some(Tab::Skills);
    let t = now();
    let skill = |id: &str, description: &str, source: Option<&str>, state: SkillState, everywhere: bool, files: u32| Skill {
        skill_id: format!("agents:{id}"),
        name: id.to_string(),
        description: description.to_string(),
        path: format!("~/.agents/skills/{id}"),
        source: source.map(str::to_string),
        state,
        everywhere,
        files,
        bytes: files as u64 * 3_100,
        warnings: vec![],
        approved_at: (state != SkillState::New).then_some(t - 86_400_000 * 3),
        problem: None,
    };
    s.skills = vec![
        skill("copywriting", "When the user wants to write, rewrite or improve marketing copy.", Some("coreyhaines31/marketingskills"), SkillState::Approved, true, 3),
        Skill { warnings: skill_warnings(), ..skill("pdf", "Fill in, split and merge PDF files.", Some("anthropics/skills"), SkillState::New, false, 3) },
        skill("react-best-practices", "React and Next.js performance guidelines from Vercel Engineering.", Some("vercel-labs/agent-skills"), SkillState::Changed, false, 60),
        skill("seo-audit", "When the user wants to audit, review or diagnose SEO issues on their site.", Some("coreyhaines31/marketingskills"), SkillState::Approved, false, 3),
        skill("old-notes", "", None, SkillState::Missing, false, 1),
    ];
    for w in &mut s.workspaces {
        if w.workspace_id == "ws_relay" {
            w.skills.enabled = vec!["agents:seo-audit".into(), "agents:react-best-practices".into()];
        }
    }
    s.project_skills.insert(
        "ws_relay".into(),
        vec![
            ProjectSkill { name: "release".into(), description: "Cut a release.".into(), path: ".claude/skills/release".into(), warnings: vec![] },
            ProjectSkill { name: "review".into(), description: "Review the diff.".into(), path: ".claude/skills/review".into(), warnings: vec![] },
        ],
    );
}

fn base(s: &mut App) {
    s.conn = Conn::Connected;
    s.hostname = "workstation".into();
    let t = now();
    s.project_roots = vec!["/home/nico/Code".into()];
    s.workspaces = vec![
        Workspace {
            workspace_id: QUICK_WORKSPACE_ID.into(),
            name: "Quick tasks".into(),
            path: "/home/nico/.local/share/agenthost-scratch".into(),
            kind: WorkspaceKind::Scratch,
            network: NetworkProfile { presets: vec![NetworkPreset::Web], custom_hosts: vec![] },
            connectors: vec!["con_gh".into()],
            skills: Default::default(),
            memory: Default::default(),
            created_at: 0,
            default_agent: None,
            default_profile_id: None,
        },
        Workspace {
            workspace_id: "ws_relay".into(),
            name: "relay".into(),
            path: "/home/nico/Code/relay".into(),
            kind: WorkspaceKind::Repo,
            network: NetworkProfile { presets: vec![NetworkPreset::Packages], custom_hosts: vec!["docs.rs".into()] },
            connectors: vec!["con_gh".into()],
            skills: Default::default(),
            memory: Default::default(),
            created_at: t,
            default_agent: Some(AgentKind::Claude),
            default_profile_id: Some("prof_work".into()),
        },
        Workspace {
            workspace_id: "ws_notes".into(),
            name: "notes".into(),
            path: "/home/nico/notes".into(),
            kind: WorkspaceKind::Folder,
            network: NetworkProfile::default(),
            connectors: vec![],
            skills: Default::default(),
            memory: Default::default(),
            created_at: t,
            default_agent: None,
            default_profile_id: None,
        },
        Workspace {
            workspace_id: "ws_demo".into(),
            name: "demo".into(),
            path: "/home/nico/Code/demo".into(),
            kind: WorkspaceKind::Folder,
            network: NetworkProfile::default(),
            connectors: vec![],
            skills: Default::default(),
            memory: Default::default(),
            created_at: t,
            default_agent: None,
            default_profile_id: None,
        },
    ];
    let sess = |id: &str, ws: &str, agent, profile: Option<&str>, state, title: &str, ago_ms: i64| Session {
        session_id: id.into(),
        workspace_id: ws.into(),
        agent,
        profile_id: profile.map(String::from),
        state,
        state_reason: None,
        acp_session_id: Some("x".into()),
        title: Some(title.into()),
        created_at: t - ago_ms,
        updated_at: t - ago_ms,
        last_seq: 0,
        archived_at: None,
        worktree: None,
        config_options: vec![],
        side_questions: false,
        commands: vec![],
        pull_request: None,
        pinned_at: None,
        queue_paused: false,
        allowed_hosts: vec![],
        forked_from: None,
        approval_mode: Default::default(),
        automation_id: None,
    };
    s.sessions = vec![
        sess("ses_q", QUICK_WORKSPACE_ID, AgentKind::Claude, Some("prof_personal"), SessionState::Idle, "What changed in Rust 1.92?", 180_000),
        sess("ses_1", "ws_relay", AgentKind::Claude, Some("prof_work"), SessionState::WaitingApproval, "Fix the flaky resume test", 40_000),
        sess("ses_2", "ws_relay", AgentKind::Codex, None, SessionState::Running, "Add OAuth refresh", 300_000),
        sess("ses_3", "ws_relay", AgentKind::Opencode, None, SessionState::Idle, "Review the relay worker", 7_200_000),
        sess("ses_5", "ws_notes", AgentKind::Codex, None, SessionState::Failed, "Tidy the reading list", 1_500_000),
        sess("ses_4", "ws_notes", AgentKind::Claude, None, SessionState::Ended, "Weekly summary", 90_000_000),
    ];
    if let Some(r) = s.sessions.iter_mut().find(|x| x.session_id == "ses_3") {
        r.pull_request = Some(SessionPullRequest { number: 48483, url: "https://github.com/nico/relay/pull/48483".into(), state: Some(PullRequestState::Open) });
    }
    if let Some(f) = s.sessions.iter_mut().find(|x| x.session_id == "ses_5") {
        f.state_reason = Some("codex exited with status 1: model rate limit reached".into());
    }
    // Several sessions in one git workspace, each on a branch of its own.
    for (id, branch) in [("ses_1", "agenthost/fix-flaky-resume"), ("ses_2", "agenthost/oauth-refresh"), ("ses_3", "agenthost/review-relay-worker")] {
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == id) {
            x.worktree = Some(SessionWorktree { path: format!("/home/nico/.local/share/agenthost/worktrees/{id}"), branch: branch.into() });
        }
    }
    if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
        x.side_questions = true;
        x.config_options = config_options();
        x.commands = commands();
    }
    let archived = |id: &str, ws: &str, agent, profile: Option<&str>, title: &str, ago_ms: i64| Session {
        state: SessionState::Ended,
        archived_at: Some(t - ago_ms),
        ..sess(id, ws, agent, profile, SessionState::Ended, title, ago_ms + 3_600_000)
    };
    s.archived = vec![
        archived("ses_a1", "ws_relay", AgentKind::Claude, Some("prof_work"), "Port the CLI to clap 5", 7_200_000),
        archived("ses_a2", QUICK_WORKSPACE_ID, AgentKind::Claude, Some("prof_personal"), "Summarise the Rust 2027 RFC", 86_400_000 * 2),
        archived("ses_a3", "ws_notes", AgentKind::Codex, None, "Draft the release notes", 86_400_000 * 9),
    ];
    s.connectors = vec![Connector {
        connector_id: "con_gh".into(),
        name: "GitHub".into(),
        url: "https://api.githubcopilot.com/mcp/".into(),
        auth: ConnectorAuth::Oauth,
        enabled: true,
        status: "ok".into(),
        status_detail: None,
        write_policy: ToolPolicy::Ask,
        read_policy: ToolPolicy::Auto,
        tools: vec![
            ConnectorTool { name: "search_issues".into(), description: Some("Search issues and pull requests".into()), kind: ToolKind::Read, policy: ToolPolicy::Auto, policy_override: None, schema_bytes: 980, schema_tokens: 240 },
            ConnectorTool { name: "get_file_contents".into(), description: Some("Read a file from a repository".into()), kind: ToolKind::Read, policy: ToolPolicy::Auto, policy_override: None, schema_bytes: 1120, schema_tokens: 280 },
            ConnectorTool { name: "create_issue".into(), description: Some("Open a new issue".into()), kind: ToolKind::Write, policy: ToolPolicy::Ask, policy_override: None, schema_bytes: 1350, schema_tokens: 340 },
            ConnectorTool { name: "create_pull_request".into(), description: Some("Open a pull request".into()), kind: ToolKind::Write, policy: ToolPolicy::Auto, policy_override: Some(ToolPolicy::Auto), schema_bytes: 1480, schema_tokens: 370 },
            ConnectorTool { name: "merge_pull_request".into(), description: Some("Merge a pull request".into()), kind: ToolKind::Write, policy: ToolPolicy::Disabled, policy_override: Some(ToolPolicy::Disabled), schema_bytes: 820, schema_tokens: 210 },
        ],
        created_at: t,
        icon: None,
        schema_bytes: 5750,
        schema_tokens: 1440,
        delivery_mode: McpDeliveryMode::Auto,
    }];
    let sentry = |id: &str, name: &str, status: &str| Connector {
        connector_id: id.into(),
        name: name.into(),
        url: "https://mcp.sentry.dev/mcp".into(),
        auth: ConnectorAuth::Oauth,
        enabled: true,
        status: status.into(),
        status_detail: None,
        write_policy: ToolPolicy::Ask,
        read_policy: ToolPolicy::Auto,
        tools: if status == "ok" {
            vec![
                ConnectorTool { name: "search_issues".into(), description: Some("Search issues in an organization".into()), kind: ToolKind::Read, policy: ToolPolicy::Auto, policy_override: None, schema_bytes: 1100, schema_tokens: 270 },
                ConnectorTool { name: "update_issue".into(), description: Some("Resolve, assign or ignore an issue".into()), kind: ToolKind::Write, policy: ToolPolicy::Ask, policy_override: None, schema_bytes: 1050, schema_tokens: 260 },
            ]
        } else {
            vec![]
        },
        created_at: t,
        icon: Some(ICON_SENTRY.into()),
        schema_bytes: if status == "ok" { 2150 } else { 0 },
        schema_tokens: if status == "ok" { 530 } else { 0 },
        delivery_mode: McpDeliveryMode::Auto,
    };
    s.connectors.push(sentry("con_sw", "Sentry (work)", "ok"));
    s.connectors.push(sentry("con_sp", "Sentry (personal)", "needs_sign_in"));
    s.connectors.push(Connector {
        connector_id: "con_dw".into(),
        name: "DeepWiki".into(),
        url: "https://mcp.deepwiki.com/mcp".into(),
        auth: ConnectorAuth::None,
        enabled: true,
        status: "ok".into(),
        status_detail: None,
        write_policy: ToolPolicy::Ask,
        read_policy: ToolPolicy::Auto,
        tools: ["read_wiki_structure", "read_wiki_contents", "ask_question"]
            .iter()
            .map(|n| ConnectorTool { name: n.to_string(), description: None, kind: ToolKind::Read, policy: ToolPolicy::Auto, policy_override: None, schema_bytes: 640, schema_tokens: 160 })
            .collect(),
        created_at: t,
        icon: None,
        schema_bytes: 1920,
        schema_tokens: 480,
        delivery_mode: McpDeliveryMode::Auto,
    });
    s.builtins = vec![
        BuiltinTool { name: "create_pull_request".into(), title: "Open pull requests".into(), description: "Opens a GitHub pull request with your GitHub CLI login.".into(), policy: ToolPolicy::Ask, can_auto: true, allowed: vec![] },
        BuiltinTool { name: "git_push".into(), title: "Push branches".into(), description: "Pushes with your git credentials. A force-push always asks.".into(), policy: ToolPolicy::Auto, can_auto: true, allowed: vec![] },
        BuiltinTool { name: "install_tool".into(), title: "Install tools on this computer".into(), description: "Runs a package manager as you, outside the sandbox. Always asks.".into(), policy: ToolPolicy::Ask, can_auto: false, allowed: vec![] },
        BuiltinTool {
            name: "run_command".into(),
            title: "Run commands as you".into(),
            description: "Runs a program as you, outside the sandbox, with your logins. Asks, except for the commands you let run.".into(),
            policy: ToolPolicy::Ask,
            can_auto: false,
            allowed: vec![vec!["gh".into(), "pr".into(), "comment".into()]],
        },
    ];
    s.devices = vec![Device {
        device_id: "dev_1".into(),
        name: "Nico's iPhone".into(),
        capabilities: vec![],
        created_at: t,
        last_seen_at: Some(t - 120_000),
        revoked_at: None,
    }];
    s.info = Some(HostInfo {
        host_id: "host_3f9a1c".into(),
        version: "0.1.0".into(),
        os: "linux".into(),
        protocol_version: 5,
        agents: vec![
            agent(AgentKind::Claude, "Claude Code", "2.1.323", Some("claude"), None, None, true),
            agent(AgentKind::Claude, "Claude Code", "2.1.323", Some("prof_work"), Some("Work"), Some("/home/nico/.claude-work"), true),
            agent(AgentKind::Claude, "Claude Code", "2.1.323", Some("prof_personal"), Some("Personal"), Some("/home/nico/.claude-p"), true),
            agent(AgentKind::Codex, "Codex", "2.6.0", Some("codex"), None, None, true),
            agent(AgentKind::Opencode, "OpenCode", "2.3.0", Some("opencode"), None, None, true),
            AgentStatus {
                agent: AgentKind::Antigravity,
                display_name: "Antigravity CLI".into(),
                installed: true,
                version: Some("1.5.14".into()),
                logged_in: false,
                available: false,
                problem: Some("not logged in".into()),
                fix: Some("agy acp --login".into()),
                sign_in: false,
                profile_id: Some("antigravity".into()),
                profile_name: None,
                config_dir: None,
            },
        ],
        sandbox: SandboxHealth {
            backend: "bubblewrap".into(),
            ok: true,
            prerequisites: ["bwrap", "socat", "rg", "node", "sandbox-runtime"].iter().map(|n| Prerequisite { name: n.to_string(), present: true, install: None }).collect(),
            runtime_version: Some("0.0.83".into()),
            problem: None,
        },
        relay: RelayStatus { configured: true, connected: true, url: Some("wss://relay.example.workers.dev".into()), error: None },
    });
    s.voice = Some(VoiceStatus { model: "Parakeet Ultra and NVIDIA Nemotron".into(), download_bytes: 962_406_053, ready: true, streaming: true, progress: None, error: None });
    automations(s);
}

/// Three automations: a nightly dependency upgrade (its last run succeeded), a Sentry webhook
/// that investigates alerts, and a weekly one that's off.
fn automations(s: &mut App) {
    let t = now();
    const H: i64 = 3_600_000;
    #[allow(clippy::too_many_arguments)]
    fn run(id: &str, auto: &str, sid: Option<&str>, trigger: RunTrigger, started: i64, took: Option<i64>, outcome: RunOutcome, summary: Option<&str>, detail: Option<&str>) -> AutomationRun {
        AutomationRun {
            run_id: id.into(),
            automation_id: auto.into(),
            session_id: sid.map(String::from),
            trigger,
            scheduled_for: matches!(trigger, RunTrigger::Schedule | RunTrigger::CatchUp).then_some(started),
            started_at: started,
            finished_at: took.map(|d| started + d),
            outcome,
            summary: summary.map(String::from),
            detail: detail.map(String::from),
        }
    }
    let deps_runs = vec![
        run("run_d3", "auto_deps", Some("ses_r3"), RunTrigger::Schedule, t - 21 * H, Some(14 * 60_000), RunOutcome::Succeeded, Some("Upgraded 14 dependencies (tokio 1.48, axum 0.9, serde 1.0.228). The build and all 212 tests pass. Opened pull request #418 from agenthost/upgrade-deps-1121."), None),
        run("run_d2", "auto_deps", Some("ses_r2"), RunTrigger::CatchUp, t - 43 * H, Some(9 * 60_000), RunOutcome::Failed, Some("axum 0.9 changed its Router API; the relay's routes need rewriting. Left it at 0.8."), Some("The agent stopped with an error: cargo test failed")),
        run("run_d1", "auto_deps", None, RunTrigger::Schedule, t - 69 * H, None, RunOutcome::Skipped, None, Some("The previous run was still going")),
    ];
    let sentry_runs = vec![run(
        "run_s1",
        "auto_sentry",
        Some("ses_r4"),
        RunTrigger::Webhook,
        t - 2 * H,
        Some(6 * 60_000),
        RunOutcome::Succeeded,
        Some("The TypeError comes from a pairing reply without a device name. Fixed the parser, added a test, and opened pull request #421."),
        Some("Sentry alert: TypeError: Cannot read properties of undefined (reading 'name')"),
    )];
    let auto = |id: &str, name: &str, enabled: bool, trigger: AutomationTrigger, prompt: &str| Automation {
        automation_id: id.into(),
        name: name.into(),
        enabled,
        workspace_id: "ws_relay".into(),
        agent: AgentKind::Claude,
        profile_id: Some("prof_work".into()),
        prompt: prompt.into(),
        trigger,
        auto_approve: vec![],
        max_minutes: 60,
        created_at: t - 30 * 24 * H,
        updated_at: t - 24 * H,
        schedule_text: None,
        next_run_at: None,
        last_run: None,
        webhook: None,
        check: None,
        check_status: None,
    };
    let mut deps = auto("auto_deps", "Upgrade dependencies", true, AutomationTrigger::Schedule { cron: "0 3 * * *".into() }, SCHEDULE_EXAMPLES[0].1);
    deps.schedule_text = Some("Every day at 03:00".into());
    deps.next_run_at = Some(t + 5 * H + 20 * 60_000);
    deps.last_run = deps_runs.first().cloned();
    deps.auto_approve = vec!["create_pull_request".into(), "git_push".into()];
    let sentry_trigger = AutomationTrigger::Webhook { source: WebhookSource::Sentry, filter: vec![], dedupe_key: None, cooldown_minutes: 24 * 60 };
    let mut sentry = auto("auto_sentry", "Investigate Sentry alerts", true, sentry_trigger, SENTRY_PROMPT);
    sentry.last_run = sentry_runs.first().cloned();
    sentry.auto_approve = vec!["create_pull_request".into()];
    sentry.max_minutes = 30;
    sentry.webhook = Some(WebhookInfo {
        url: Some("https://relay.example.workers.dev/hooks/ah_4f2c9e1b7d/wh_Zq81mXk3".into()),
        has_secret: true,
        last_delivery: Some(WebhookDelivery { at: t - 2 * H, result: "started".into(), detail: "Alert \u{201c}Errors in relay-worker\u{201d}: TypeError: Cannot read properties of undefined (reading 'name')".into() }),
    });
    let mut weekly = auto("auto_tidy", "Weekly maintenance", false, AutomationTrigger::Schedule { cron: "0 8 * * 1".into() }, SCHEDULE_EXAMPLES[1].1);
    weekly.schedule_text = Some("Every Monday at 08:00".into());
    weekly.workspace_id = "ws_notes".into();
    weekly.profile_id = None;
    s.automations = vec![deps, sentry, weekly];
    s.runs.insert("auto_deps".into(), deps_runs);
    s.runs.insert("auto_sentry".into(), sentry_runs);
    s.runs.insert("auto_tidy".into(), vec![]);
}

/// A host with checks (protocol 26) and an automation that uses one: it looks every five
/// minutes and has started nothing for a day.
fn automation_with_check(s: &mut App) {
    automations_screen(s, "auto_ci");
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 26;
    }
    let t = now();
    const H: i64 = 3_600_000;
    const PROMPT: &str = "CI failed on main: {{check.output}}\n\nRead the failing job's log, find the cause and fix it on this branch with a test. Push the branch and open a pull request.";
    // Looks every five minutes and has cost nothing for a day: the check found nothing to do.
    let mut ci = Automation {
        automation_id: "auto_ci".into(),
        name: "Fix failing CI".into(),
        enabled: true,
        workspace_id: "ws_relay".into(),
        agent: AgentKind::Claude,
        profile_id: Some("prof_work".into()),
        prompt: PROMPT.into(),
        trigger: AutomationTrigger::Schedule { cron: "*/5 * * * *".into() },
        auto_approve: vec![],
        max_minutes: 60,
        created_at: t - 30 * 24 * H,
        updated_at: t - 24 * H,
        schedule_text: None,
        next_run_at: None,
        last_run: None,
        webhook: None,
        check: None,
        check_status: None,
    };
    ci.schedule_text = Some("Every 5 minutes".into());
    ci.next_run_at = Some(t + 3 * 60_000);
    ci.auto_approve = vec!["create_pull_request".into(), "git_push".into()];
    ci.check = Some(AutomationCheck {
        command: "gh run list --branch main --limit 1 --json databaseId,conclusion,url --jq '.[] | select(.conclusion==\"failure\") | \"\\(.databaseId) \\(.url)\"'".into(),
        timeout_seconds: 60,
        only_when_changed: true,
    });
    ci.check_status = Some(CheckStatus { at: t - 2 * 60_000, result: "quiet".into(), detail: "Nothing to do.".into(), quiet_count: 291, quiet_since: Some(t - 24 * H - 15 * 60_000) });
    s.automations.push(ci);
    s.runs.insert("auto_ci".into(), vec![]);
}

/// A host with notes (protocol 9): ideas kept for later in relay and demo; one became a
/// session, one is done.
fn notes(s: &mut App) {
    session(s);
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 9;
    }
    let t = now();
    const H: i64 = 3_600_000;
    let note = |id: &str, ws: &str, text: &str, ago: i64, done: Option<i64>, sessions: &[&str]| Note {
        note_id: id.into(),
        workspace_id: ws.into(),
        text: text.into(),
        done_at: done.map(|d| t - d),
        session_ids: sessions.iter().map(|x| x.to_string()).collect(),
        created_at: t - ago,
        updated_at: t - ago,
    };
    s.notes = vec![
        note("note_rate", "ws_relay", "Rate-limit pairing attempts\nA phone that keeps failing the handshake should back off, not hammer the relay.\nMaybe 5 tries a minute per device key, then a cool-down the desktop can clear.", 2 * H, None, &[]),
        note("note_oauth", "ws_relay", "Refresh OAuth tokens before they expire\nNot only on a 401: check expires_at when a session starts.", 26 * H, None, &["ses_2"]),
        note("note_icons", "ws_demo", "Try a darker app icon\nGlass rim, no green.", 50 * H, None, &[]),
        note("note_flaky", "ws_relay", "Find why the resume test is flaky", 72 * H, Some(5 * H), &["ses_1"]),
    ];
    crate::model::sort_notes(&mut s.notes);
    s.screen = Screen::Notes;
    s.sel_note = Some("note_rate".into());
    s.note_base = s.notes[0].text.clone();
    s.note_edit = rune::TextEdit::new(s.note_base.clone());
}

/// A host with the workspace memory notebook (protocol 27): relay's Brief + two Topic Pages,
/// consolidation status, and reversible changelog; demo has memory off.
fn memory(s: &mut App) {
    session(s);
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 27;
    }
    let t = now();
    const H: i64 = 3_600_000;
    let page = |id: &str, slug: &str, title: &str, summary: &str, body: &str, ver: i64, actor: MemoryActor, agent: Option<&str>, ago: i64| MemoryPage {
        page_id: id.into(),
        workspace_id: "ws_relay".into(),
        slug: slug.into(),
        title: title.into(),
        summary: summary.into(),
        body: body.into(),
        version: ver,
        updated_by: actor,
        agent: agent.map(String::from),
        created_at: t - ago * 2,
        updated_at: t - ago,
    };
    let brief = page(
        "mpage_brief",
        BRIEF_SLUG,
        "Brief",
        "",
        "- Push notifications go through the relay, which holds the APNs key (never the host).\n- macOS CI runs only on main or with the `macos` label (10x cost).\n- Never start real Chromium in a session; browser tests gate on AGENTHOST_TEST_BROWSER=1.",
        3,
        MemoryActor::Consolidation,
        Some("claude"),
        2 * H,
    );
    let topics = vec![
        page(
            "mpage_arch",
            "architecture-decisions",
            "Architecture & Decisions",
            "Host vs relay ownership, protocol versioning, and SQLite choices",
            "## Push & Relay\nThe relay holds the APNs key so paired phones work while the host sleeps behind NAT.\n\n## Storage\nAll workspace metadata, notes, and memory live in one SQLite database.",
            2,
            MemoryActor::Agent,
            Some("claude"),
            5 * H,
        ),
        page(
            "mpage_ci",
            "testing-ci",
            "Testing & CI",
            "Sandbox limits, macOS label policy, and browser test gating",
            "- macOS CI jobs run only on `main`, with the `macos` label, or when `desktop/` changes.\n- Browser tests require `AGENTHOST_TEST_BROWSER=1`.",
            1,
            MemoryActor::User,
            None,
            26 * H,
        ),
    ];
    s.mem.pages = MemoryPagesResult {
        brief: Some(brief),
        topics,
        pending_sessions: 3,
        consolidating: false,
        last_consolidated_at: Some(t - 2 * H),
        last_error: None,
    };
    s.mem.revisions = vec![
        MemoryRevision {
            revision_id: "mrev_con1".into(),
            workspace_id: "ws_relay".into(),
            actor: MemoryActor::Consolidation,
            agent: Some("claude".into()),
            summary: "Consolidated 5 sessions: updated Brief with macOS CI and Chromium rules".into(),
            source_session_ids: vec!["ses_1".into(), "ses_2".into(), "ses_3".into(), "ses_4".into(), "ses_5".into()],
            changes: vec![MemoryPageChange {
                slug: BRIEF_SLUG.into(),
                action: MemoryPageChangeKind::Updated,
                before: Some(MemoryPageSnapshot {
                    title: "Brief".into(),
                    summary: String::new(),
                    body: "- Push notifications go through the relay.".into(),
                }),
                after: Some(MemoryPageSnapshot {
                    title: "Brief".into(),
                    summary: String::new(),
                    body: "- Push notifications go through the relay, which holds the APNs key.\n- macOS CI runs only on main or with the `macos` label.".into(),
                }),
            }],
            reverted_by: None,
            reverts: None,
            created_at: t - 2 * H,
        },
        MemoryRevision {
            revision_id: "mrev_old".into(),
            workspace_id: "ws_relay".into(),
            actor: MemoryActor::Agent,
            agent: Some("codex".into()),
            summary: "Created testing-ci topic page".into(),
            source_session_ids: vec!["ses_a1".into()],
            changes: vec![MemoryPageChange {
                slug: "testing-ci".into(),
                action: MemoryPageChangeKind::Created,
                before: None,
                after: Some(MemoryPageSnapshot {
                    title: "Testing & CI".into(),
                    summary: "Sandbox limits and CI rules".into(),
                    body: "- macOS CI runs only on main.".into(),
                }),
            }],
            reverted_by: Some("mrev_undo".into()),
            reverts: None,
            created_at: t - 26 * H,
        },
    ];
    s.mem.ws = Some("ws_relay".into());
    s.mem.loaded = true;
    s.mem.revisions_loaded = true;
    if let Some(w) = s.workspaces.iter_mut().find(|w| w.workspace_id == "ws_demo") {
        w.memory.enabled = false;
    }
    s.screen = Screen::Memory;
}

/// ses_1 on a host with memory: its first message got the Brief + 2 topics,
/// and the agent updated memory immediately (with Undo on its card).
fn memory_session(s: &mut App) {
    memory(s);
    let sid = "ses_1";
    let rows = vec![
        (0, EventType::SessionState, json!({"state": "created"})),
        (1_000, EventType::Prompt, json!({"text": "Why do pushes fail on the staging phone?"})),
        (1_100, EventType::SessionState, json!({"state": "running", "prompt_seq": 2, "memory": {"brief": true, "topics": 2}})),
        (4_000, EventType::ToolCall, json!({"tool_call_id": "t_read", "name": "Read relay/src/push.rs", "kind": "read", "arguments": {"path": "relay/src/push.rs"}, "source": "sandbox"})),
        (4_100, EventType::ToolResult, json!({"tool_call_id": "t_read", "status": "completed"})),
        (9_000, EventType::ToolCall, json!({"tool_call_id": "mcp_write", "name": "memory_write", "exposed_name": "agenthost__memory_write", "arguments": {"slug": "external-services", "title": "External Services", "summary": "APNs staging and production hosts", "body": "Staging phones need the sandbox APNs host.", "reason": "Documented staging APNs host"}, "source": "mcp", "connector_id": "agenthost", "connector_name": "AgentOS"})),
        (9_200, EventType::ToolResult, json!({"tool_call_id": "mcp_write", "name": "memory_write", "status": "completed", "output": "Updated `external-services` (v1): Documented staging APNs host", "source": "mcp", "connector_id": "agenthost", "revision_id": "mrev_staging", "slug": "external-services"})),
        (12_000, EventType::AgentMessage, json!({"text": "Staging builds get development tokens, which only the sandbox APNs host accepts. I updated the External Services memory page."})),
        (12_500, EventType::TurnEnd, json!({"stop_reason": "end_turn"})),
    ];
    let events: Vec<Event> = rows.into_iter().enumerate().map(|(i, (at, kind, p))| ev(sid, i as i64 + 1, at, kind, p)).collect();
    let t = s.transcripts.entry(sid.into()).or_default();
    t.last_seq = events.len() as i64;
    t.events = events;
    t.pending.clear();
    s.approvals.clear();
    idle(s, sid);
    s.screen = Screen::Session(sid.into());
}

/// The Automations screen on one automation. The newest runs' sessions are in the sidebar,
/// open for follow-up questions.
fn automations_screen(s: &mut App, id: &str) {
    base(s);
    s.screen = Screen::Automations;
    s.sel_auto = Some(id.into());
    let t = now();
    const H: i64 = 3_600_000;
    let run_session = |id: &str, auto: &str, title: &str, ago: i64| Session {
        session_id: id.into(),
        workspace_id: "ws_relay".into(),
        agent: AgentKind::Claude,
        profile_id: Some("prof_work".into()),
        state: SessionState::Idle,
        state_reason: None,
        acp_session_id: Some("x".into()),
        title: Some(title.into()),
        created_at: t - ago,
        updated_at: t - ago + 600_000,
        last_seq: 0,
        archived_at: None,
        worktree: None,
        config_options: vec![],
        side_questions: false,
        commands: vec![],
        automation_id: Some(auto.into()),
        pull_request: None,
        pinned_at: None,
        queue_paused: false,
        allowed_hosts: vec![],
        forked_from: None,
        approval_mode: Default::default(),
    };
    s.sessions.push(run_session("ses_r3", "auto_deps", "Upgrade dependencies", 21 * H));
    s.sessions.push(run_session("ses_r4", "auto_sentry", "Investigate Sentry alerts", 2 * H));
}

/// The editor on an existing automation (as Edit… opens it), its schedule checked.
fn edit_automation(s: &mut App, id: &str) {
    automations_screen(s, id);
    s.edit_automation(id);
    if s.draft.trigger == crate::model::TriggerKind::Schedule {
        s.draft.check = Some(ScheduleCheck { error: None, text: Some("Every day at 03:00".into()), next: vec![now() + 5 * 3_600_000, now() + 29 * 3_600_000, now() + 53 * 3_600_000] });
    }
}

/// Claude Code's slash commands as ACP reports them: its own, the project's skills and yours.
fn commands() -> Vec<SessionCommand> {
    [
        ("compact", "Free up context by summarising the conversation so far"),
        ("context", "Show what is using the context window"),
        ("init", "Write a CLAUDE.md that describes this codebase"),
        ("review", "Review a pull request"),
        ("security-review", "Review the changes on this branch for security problems"),
        ("simplify", "Review the changed code for reuse and simplification"),
        ("project:release", "Cut a release: bump versions, write the changelog, tag"),
        ("project:relay-deploy", "Deploy the relay worker and check it answers"),
        ("skills:frontend-design", "Build distinctive, production-grade interfaces"),
        ("skills:seo-audit", "Audit a page for search: titles, structure, speed"),
        ("skills:pdf", "Read, fill in and make PDF files"),
        ("skills:dataviz", "Charts that read as one system, light and dark"),
    ]
    .into_iter()
    .map(|(name, what)| SessionCommand { name: name.into(), description: what.into(), hint: None })
    .collect()
}

/// Claude Code's settings as ACP reports them: a model, an effort and fast mode.
fn config_options() -> Vec<SessionConfigOption> {
    let v = |value: &str, name: &str, d: Option<&str>| SessionConfigValue { value: value.into(), name: name.into(), description: d.map(String::from) };
    vec![
        SessionConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: None,
            category: Some("model".into()),
            current_value: "opus".into(),
            options: vec![v("default", "Default (recommended)", Some("Opus 4.5 for hard problems, Sonnet 4.5 for the rest")), v("opus", "Opus 4.5", Some("The most capable")), v("sonnet", "Sonnet 4.5", Some("Fast, for everyday tasks")), v("haiku", "Haiku 4.5", Some("The fastest"))],
        },
        SessionConfigOption {
            id: "effort".into(),
            name: "Effort".into(),
            description: Some("How long the model thinks".into()),
            category: Some("thought_level".into()),
            current_value: "high".into(),
            options: vec![v("low", "Low", None), v("medium", "Medium", None), v("high", "High", None), v("max", "Max", None)],
        },
        SessionConfigOption {
            id: "fast".into(),
            name: "Fast mode".into(),
            description: Some("Faster output at a higher cost".into()),
            category: None,
            current_value: "on".into(),
            options: vec![v("on", "On", None), v("off", "Off", None)],
        },
        SessionConfigOption { id: "mode".into(), name: "Mode".into(), description: None, category: Some("mode".into()), current_value: "default".into(), options: vec![v("default", "Ask", None), v("plan", "Plan", None)] },
    ]
}

/// Two side conversations in ses_1: one answered, one still streaming.
fn side(s: &mut App) {
    let sid = "ses_1";
    let t = s.transcripts.entry(sid.into()).or_default();
    let n = t.last_seq;
    let more = vec![
        ev(sid, n + 1, 40_000, EventType::SideQuestion, json!({"side_id": "side_a", "text": "Why does wait_state poll instead of subscribing to events?"})),
        ev(sid, n + 2, 46_000, EventType::SideMessage, json!({"side_id": "side_a", "text": "It predates `events.subscribe`: the helper was written when the host only had `session.get`. Polling every 50 ms is simple but racy, because the state can change and change back between polls.\n\nSubscribing would make the test **deterministic**:\n\n```rust\nlet mut sub = client.subscribe(&sid, last_seq).await?;\nwhile let Some(e) = sub.next().await { /* … */ }\n```"})),
        ev(sid, n + 3, 46_500, EventType::SideEnd, json!({"side_id": "side_a", "stop_reason": "end_turn"})),
        ev(sid, n + 4, 50_000, EventType::SideQuestion, json!({"side_id": "side_b", "text": "Is the same race in the iOS client's reconnect?"})),
    ];
    t.events.extend(more);
    t.last_seq = n + 4;
    t.side_live.insert("side_b".into(), "Probably not. The iOS client resubscribes from its last `seq` on every reconnect, so a state change that happens".into());
    s.panel_open = true;
    s.panel_tab = crate::model::PanelTab::Side;
    s.side_tab.insert(sid.into(), "side_b".into());
}

fn suggestions() -> Vec<ConnectorSuggestion> {
    let sug = |domain: &str, name: &str, d: &str, url: &str, auth: &str, icon: Option<&str>| ConnectorSuggestion {
        domain: domain.into(),
        name: name.into(),
        description: Some(d.into()),
        url: url.into(),
        auth: auth.into(),
        icon: icon.map(String::from),
    };
    vec![
        sug("linear.app", "Linear", "Find, create and update issues, projects and comments", "https://mcp.linear.app/mcp", "oauth", Some(ICON_LINEAR)),
        sug("sentry.io", "Sentry", "Search issues and events, and look into errors", "https://mcp.sentry.dev/mcp", "oauth", Some(ICON_SENTRY)),
        sug("stripe.com", "Stripe", "Payments, customers and subscriptions", "https://mcp.stripe.com", "api_key", Some(ICON_STRIPE)),
        sug("deepwiki.com", "DeepWiki", "Ask questions about any public GitHub repository", "https://mcp.deepwiki.com/mcp", "none", None),
    ]
}

fn agent(kind: AgentKind, name: &str, version: &str, id: Option<&str>, profile: Option<&str>, dir: Option<&str>, ok: bool) -> AgentStatus {
    AgentStatus {
        agent: kind,
        display_name: name.into(),
        installed: true,
        version: Some(version.into()),
        logged_in: ok,
        available: ok,
        problem: None,
        fix: None,
        sign_in: kind == AgentKind::Claude,
        profile_id: id.map(String::from),
        profile_name: profile.map(String::from),
        config_dir: dir.map(String::from),
    }
}

fn transcript(s: &mut App) {
    let sid = "ses_1";
    // (time, kind, payload); seqs follow the order.
    let rows = vec![
        (0, EventType::SessionState, json!({"state": "created"})),
        (1_000, EventType::Prompt, json!({"text": "The resume test fails about one run in ten on CI. Find out why and fix it.", "device": "iPhone"})),
        (2_000, EventType::AgentThought, json!({"text": "Look at the test first, then the actor's restart path."})),
        (5_000, EventType::ToolCall, json!({"tool_call_id": "t0", "name": "Read crates/host/tests/resume.rs", "kind": "read", "arguments": {"path": "crates/host/tests/resume.rs"}, "source": "sandbox"})),
        (5_100, EventType::ToolResult, json!({"tool_call_id": "t0", "status": "completed"})),
        (7_000, EventType::ToolCall, json!({"tool_call_id": "tg", "name": "grep -rn \"fn wait_state\" crates/host/tests", "kind": "execute", "arguments": {"command": "grep -rn \"fn wait_state\" crates/host/tests"}, "source": "sandbox"})),
        (7_300, EventType::ToolResult, json!({"tool_call_id": "tg", "status": "completed", "output": "crates/host/tests/common/mod.rs:88:pub async fn wait_state("})),
        (14_000, EventType::ToolCall, json!({"tool_call_id": "t1", "name": "cargo test -p agenthost-host resume", "kind": "execute", "arguments": {"command": "cargo test -p agenthost-host resume"}, "source": "sandbox"})),
        (22_400, EventType::ToolResult, json!({"tool_call_id": "t1", "status": "completed", "output": "running 1 test\ntest resume_after_host_restart_keeps_history ... ok\n\ntest result: ok. 1 passed; 0 failed; finished in 3.21s"})),
        (23_000, EventType::NetDenied, json!({"host": "index.crates.io", "port": 443, "reason": "host is not on the allow list"})),
        (30_000, EventType::AgentMessage, json!({"text": "The test passes locally. The flake comes from a race: `wait_state` polls before the resumed session writes its first event, so a slow CI runner sees the old state. I made the helper wait for the event instead and opened an issue to track the timeout."})),
        (31_000, EventType::ToolCall, json!({"tool_call_id": "t2", "name": "Edited crates/host/tests/common/mod.rs", "kind": "edit", "arguments": {"path": "crates/host/tests/common/mod.rs"}, "source": "sandbox"})),
        (31_600, EventType::ToolResult, json!({"tool_call_id": "t2", "status": "completed", "output": "1 file changed, 12 insertions(+), 3 deletions(-)"})),
        (33_000, EventType::ApprovalRequested, json!({"approval_id": "apr_1", "connector_name": "GitHub", "tool": "create_issue", "arguments": {"repo": "nico/relay", "title": "Resume test: wait for the first event, not the state", "body": "Flake seen in 1 of 10 CI runs …"}})),
    ];
    let events: Vec<Event> = rows.into_iter().enumerate().map(|(i, (at, kind, p))| ev(sid, i as i64 + 1, at, kind, p)).collect();
    let t = s.transcripts.entry(sid.into()).or_default();
    t.last_seq = events.len() as i64;
    t.events = events;
    s.approvals = vec![PendingApproval {
        approval_id: "apr_1".into(),
        session_id: sid.into(),
        connector_id: "con_gh".into(),
        connector_name: "GitHub".into(),
        tool: "create_issue".into(),
        arguments: json!({"repo": "nico/relay"}),
        requested_at: now(),
        expires_at: now() + 570_000,
        summary: None,
    }];
    s.expanded.insert("act-3".into());
    s.expanded.insert("t1".into());
}

/// Home on a host that counts (protocol 29): a request waiting, a reply not read, an open
/// pull request, and a week's numbers including flow, projects and tokens.
fn home_numbers(s: &mut App) {
    session(s);
    if let Some(i) = &mut s.info {
        i.protocol_version = 29;
    }
    s.screen = Screen::Home;
    // ses_q's reply arrived after everything was last seen.
    s.seen = Some(s.sessions.iter().map(|x| (x.session_id.clone(), x.last_seq)).collect());
    if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_q") {
        x.last_seq += 3;
    }
    let t = now();
    let claude_tok = TokenStats { input: 5_100_000, cached: 34_800_000, output: 1_900_000 };
    let opencode_tok = TokenStats { input: 950_000, cached: 3_350_000, output: 300_000 };
    let agy_tok = TokenStats { input: 350_000, cached: 1_350_000, output: 100_000 };
    let mut total_tok = TokenStats::default();
    total_tok.add(&claude_tok);
    total_tok.add(&opencode_tok);
    total_tok.add(&agy_tok);
    s.stats = Some(Stats {
        since: Some(t - 7 * 86_400_000),
        until: t,
        now: StatsPeriod { sessions: 23, pull_requests: 14, turns: 142, turn_ms: 142 * 222_000, approvals_asked: 64, approvals_answered: 60, approvals_approved: 55, approval_wait_ms: 60 * 370_000 },
        before: Some(StatsPeriod { sessions: 18, pull_requests: 9, turns: 120, turn_ms: 120 * 250_000, approvals_asked: 51, approvals_answered: 50, approvals_approved: 47, approval_wait_ms: 50 * 305_000 }),
        sessions_ended: 18,
        sessions_failed: 2,
        sessions_live: 3,
        prs_merged: 11,
        prs_open: 2,
        prs_closed: 1,
        prs_unknown: 0,
        agents: vec![
            AgentStats { agent: AgentKind::Claude, sessions: 15, turns: 96, turn_ms: 96 * 200_000, tokens: claude_tok },
            AgentStats { agent: AgentKind::Opencode, sessions: 6, turns: 38, turn_ms: 38 * 291_000, tokens: opencode_tok },
            AgentStats { agent: AgentKind::Antigravity, sessions: 2, turns: 8, turn_ms: 8 * 128_000, tokens: agy_tok },
        ],
        asked_most: vec![
            AskedCount { label: "git_push".into(), code: true, count: 21 },
            AskedCount { label: "cargo test".into(), code: true, count: 17 },
            AskedCount { label: "nano · write_html".into(), code: false, count: 9 },
        ],
        daily: vec![2, 4, 3, 0, 1, 5, 3, 4, 6, 2, 0, 1, 4, 3],
        wall_ms: 16_500_000,
        peak_concurrent: 4,
        off_hours_ms: 6_930_000,
        tool_calls: 1_600,
        prompts_by_person: 96,
        remote_prompts: 14,
        remote_approvals: 39,
        projects: vec![
            ProjectStats { workspace_id: "ws_1".into(), name: "relay".into(), scratch: false, sessions: 12, pull_requests: 9, turns: 78, turn_ms: 17_400_000 },
            ProjectStats { workspace_id: "ws_2".into(), name: "demo".into(), scratch: false, sessions: 7, pull_requests: 5, turns: 44, turn_ms: 10_200_000 },
            ProjectStats { workspace_id: "ws_quick".into(), name: "Quick tasks".into(), scratch: true, sessions: 4, pull_requests: 0, turns: 20, turn_ms: 3_924_000 },
        ],
        tokens: total_tok,
    });
}

/// A word no line can hold: an encoded command, pasted whole.
/// The `transcript` scene with `turns` more turns in its session, each a message, a thought,
/// two tool calls and a reply with a list, a table and a code block: a long session to time
/// the view on (see the `long_transcript_commit_time` test).
pub(crate) fn long_transcript(s: &mut App, turns: usize) {
    sidebar(s);
    let sid = "ses_1";
    let t = s.transcripts.entry(sid.into()).or_default();
    let mut seq = t.events.len() as i64;
    let mut push = |at: i64, kind: EventType, p: Value| {
        seq += 1;
        t.events.push(ev(sid, seq, at, kind, p));
    };
    for i in 0..turns {
        let at = 40_000 + i as i64 * 10_000;
        push(at, EventType::Prompt, json!({"text": format!("Turn {i}: tighten the retry loop in `actor.rs` and say what changed.")}));
        push(at + 500, EventType::AgentThought, json!({"text": "Read the loop, then the tests that cover it."}));
        for (j, cmd) in ["cat crates/host/src/actor.rs", "cargo test -p agenthost-host actor"].iter().enumerate() {
            let cid = format!("lt{i}-{j}");
            push(at + 1_000 + j as i64 * 1_000, EventType::ToolCall, json!({"tool_call_id": cid, "name": cmd, "kind": "execute", "arguments": {"command": cmd}, "source": "sandbox"}));
            push(at + 1_400 + j as i64 * 1_000, EventType::ToolResult, json!({"tool_call_id": cid, "status": "completed", "output": "test result: ok. 12 passed; 0 failed"}));
        }
        push(
            at + 4_000,
            EventType::AgentMessage,
            json!({"text": format!("## Turn {i}\n\nThe loop now backs off between tries, and gives up after the fifth:\n\n- the wait doubles from 50 ms, [as the docs say](https://example.org/retry)\n- a **cancelled** session stops at once\n- `retry_after` from the agent wins over both\n\n| Try | Wait |\n|---|---|\n| 1 | 50 ms |\n| 2 | 100 ms |\n| 3 | 200 ms |\n\n```rust\nfor attempt in 0..5 {{\n    match step().await {{\n        Ok(v) => return Ok(v),\n        Err(e) if e.is_transient() => sleep(base << attempt).await,\n        Err(e) => return Err(e),\n    }}\n}}\n```\n\nAll twelve actor tests pass.")}),
        );
    }
    t.last_seq = seq;
}

pub(crate) const LONG_WORD: &str = "JABzAHQAdQBiAD0AQAAiAA0ACgBzAGMAaAB0AGEAcwBrAHMAIAAvAGMAcgBlAGEAdABlACAALwB0AG4AIAAiAFUAcABkAGEAdABlAEMAaABlAGMAawAiACAALwB0AHIAIAAiAHAAbwB3AGUAcgBzAGgAZQBsAGwALgBlAHgAZQAgAC0AVwBpAG4AZABvAHcAUwB0AHkAbABlACAASABpAGQAZABlAG4AIAAtAEUAeABlAGMAdQB0AGkAbwBuAFAAbwBsAGkAYwB5ACAAQgB5AHAAYQBzAHMAIAAtAEYAaQBsAGUAIABDADoAXABVAHMAZQByAHMAXABQAHUAYgBsAGkAYwBcAHUAcABkAGEAdABlAC4AcABzADEAIgAgAC8AcwBjACAAbwBuAGwAbwBnAG8AbgAgAC8AcgBsACAAaABpAGcAaABlAHMAdAANAAoAIgBAAA0ACgBJAG4AdgBvAGsAZQAtAEUAeABwAHIAZQBzAHMAaQBvAG4AIAAkAHMAdAB1AGIAIAB8ACAATwB1AHQALQBOAHUAbABsAA==";

/// ses_1 with a word too long for its line everywhere text is shown: what was asked, the
/// agent's thought, a command and what it printed, the reply, an approval, a message on its
/// way and the one being written.
fn long_words(s: &mut App) {
    session(s);
    let sid = "ses_1";
    let w = LONG_WORD;
    let reply = format!("It decodes to a scheduled task. The whole value is {w} and the same as code is `{w}`.\n\n- {w}\n- A task named UpdateCheck that runs at logon\n\n| Field | Value |\n| --- | --- |\n| Encoded | {w} |\n| Runs | At logon |\n\n> {w}\n\nhttps://example.com/decode?value={w}");
    let rows = vec![
        (0, EventType::SessionState, json!({"state": "created"})),
        (1_000, EventType::Prompt, json!({"text": format!("what does this do?\n{w}")})),
        (2_000, EventType::AgentThought, json!({"text": format!("Base64, UTF-16: {w}")})),
        (5_000, EventType::ToolCall, json!({"tool_call_id": "tl", "name": format!("echo '{w}' | base64 -d"), "kind": "execute", "arguments": {"command": format!("echo '{w}' | base64 -d")}, "source": "sandbox"})),
        (5_900, EventType::ToolResult, json!({"tool_call_id": "tl", "status": "completed", "output": w})),
        (6_000, EventType::ToolCall, json!({"tool_call_id": "tr", "name": "Read notes/task.txt", "kind": "read", "arguments": {"path": format!("notes/{w}.txt")}, "source": "sandbox"})),
        (6_100, EventType::ToolResult, json!({"tool_call_id": "tr", "status": "completed"})),
        (9_000, EventType::AgentMessage, json!({"text": reply})),
        (12_000, EventType::ApprovalRequested, json!({"approval_id": "apr_1", "connector_name": "GitHub", "tool": "create_issue", "arguments": {"repo": "nico/relay", "title": w, "body": format!("Seen in a pasted command: {w}")}})),
    ];
    let events: Vec<Event> = rows.into_iter().enumerate().map(|(i, (at, kind, p))| ev(sid, i as i64 + 1, at, kind, p)).collect();
    let t = s.transcripts.entry(sid.into()).or_default();
    t.last_seq = events.len() as i64;
    t.events = events;
    t.pending = vec![crate::model::PendingPrompt { prompt_id: "p_long".into(), payload: json!({"text": w}) }];
    s.expanded = ["act-3", "th-3", "tl", "tr"].into_iter().map(String::from).collect();
    s.prompt = rune::TextEdit::new(format!("and this one? {w}"));
}

/// The code in [`markdown`]'s reply, as its Copy button puts it on the clipboard.
pub(crate) const MARKDOWN_CODE: &str = "cargo test -p agenthost-host --test resume\ncargo test -p agenthost-desktop";

/// What [`markdown`]'s reply answers: a message of yours with Markdown in it.
pub(crate) const MARKDOWN_PROMPT: &str = "How do I check the **fix**, and how much faster is it?\nI need:\n- the commands for `cargo`\n- timings as a table, not in a <details> block";

/// ses_1 with a message of yours written in Markdown, and a reply that has a code block to
/// copy, a table wider than the column, and two sections.
fn markdown(s: &mut App) {
    session(s);
    let sid = "ses_1";
    let reply = format!(
        "Run these to check it:\n\n```sh\n{MARKDOWN_CODE}\n```\n\n\
         ## Timings\n\n\
         Here is where each test spends its time:\n\n\
         | Test | File | Before | After | Runner | Commit | Notes |\n\
         | --- | --- | ---: | ---: | --- | --- | --- |\n\
         | resume_after_restart | crates/host/tests/resume.rs | 4.81 s | 0.92 s | ubuntu-24.04-arm64-large | 9f86d081884c7d65 | waits_for_first_event_instead_of_polling |\n\
         | resume_keeps_the_worktree | crates/host/tests/resume.rs | 3.10 s | 0.88 s | macos-15-xlarge-arm64 | 2b0b822cd15d6c15 | worktree_reused_from_previous_session_state |\n\
         | sessions_survive_update | crates/host/tests/update.rs | 6.02 s | 1.40 s | ubuntu-24.04-arm64-large | b0f00a08a3bf4f1b | restarts_host_binary_between_turns_twice |\n\n\
         ## Next\n\nNothing else is slow.\n"
    );
    let rows = vec![
        (0, EventType::SessionState, json!({"state": "created"})),
        (1_000, EventType::Prompt, json!({"text": MARKDOWN_PROMPT})),
        (9_000, EventType::AgentMessage, json!({"text": reply})),
    ];
    let events: Vec<Event> = rows.into_iter().enumerate().map(|(i, (at, kind, p))| ev(sid, i as i64 + 1, at, kind, p)).collect();
    let t = s.transcripts.entry(sid.into()).or_default();
    t.last_seq = events.len() as i64;
    t.events = events;
    t.pending.clear();
    s.approvals.clear();
    idle(s, sid);
}

fn chip(s: &mut App) {
    use crate::model::{FileState, PendingFile};
    s.files.insert(
        "ses_1".into(),
        vec![PendingFile { local_id: 1, name: "ci-run-4812.log".into(), state: FileState::Ready(Attachment { attachment_id: "att_9".into(), name: "ci-run-4812.log".into(), mime: "text/plain".into(), size: 49_152 }), preview: None }],
    );
}

/// The session's turn ended: it waits for you.
fn idle(s: &mut App, id: &str) {
    if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == id) {
        x.state = SessionState::Idle;
    }
}

fn session(s: &mut App) {
    base(s);
    transcript(s);
    s.screen = Screen::Session("ses_1".into());
}

/// ses_1 between turns on a host that can hand a session to another agent (protocol 35).
fn handoff(s: &mut App) {
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 35;
    }
    if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
        x.state = SessionState::Idle;
    }
}

/// The right panel on its Terminal tab in ses_1: two of the host's terminals, the first
/// with a little work in it.
fn terminal(s: &mut App) {
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 10;
    }
    let prompt = "\x1b[1;32mnico@workstation\x1b[0m \x1b[1;34mrelay\x1b[0m \x1b[35m(agenthost/fix-flaky-resume)\x1b[0m $ ";
    let out = [
        format!("{prompt}git status --short\r\n"),
        " \x1b[31mM\x1b[0m crates/host/tests/resume.rs\r\n".into(),
        " \x1b[31mM\x1b[0m crates/host/src/session.rs\r\n".into(),
        "\x1b[31m??\x1b[0m notes.md\r\n".into(),
        format!("{prompt}cargo test -p agenthost-host resume\r\n"),
        "\x1b[1;32m   Compiling\x1b[0m agenthost-host v0.1.0\r\n".into(),
        "\x1b[1;32m    Finished\x1b[0m `test` profile in 14.2s\r\n".into(),
        "\r\nrunning 3 tests\r\n".into(),
        "test resume_after_restart ... \x1b[32mok\x1b[0m\r\n".into(),
        "test resume_keeps_the_worktree ... \x1b[32mok\x1b[0m\r\n".into(),
        "test resume_twice ... \x1b[31mFAILED\x1b[0m\r\n".into(),
        "\r\ntest result: \x1b[31mFAILED\x1b[0m. 2 passed; 1 failed; \x1b[33m日本語\x1b[0m ✓\r\n".into(),
        prompt.to_string(),
    ]
    .concat();
    s.terminal_sample("term_1", "/home/nico/.local/share/agenthost/worktrees/ses_1", 600_000, None, &out);
    s.terminal_sample("term_2", "/home/nico/Code/relay", 300_000, None, "\x1b]0;npm run dev\x07\x1b[36mready\x1b[0m on http://localhost:8787\r\n");
    s.select_terminal("term_1");
    s.show_panel(crate::model::PanelTab::Terminal);
}

/// The right panel on its Browser tab in ses_1: the relay workspace's browser, with the
/// tab ses_1's agent opened (on show, with a picture) and one you opened.
fn browser(s: &mut App) {
    use agenthost_proto::*;
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 12;
    }
    let tab = |id: &str, url: &str, title: &str, session: Option<&str>, w: u32, h: u32| BrowserTab {
        tab_id: id.into(),
        url: url.into(),
        title: title.into(),
        loading: false,
        session_id: session.map(str::to_string),
        width: w,
        height: h,
        scale: 1.0,
        can_go_back: session.is_some(),
        can_go_forward: false,
        opener_id: None,
        favicon: None,
        cursor: None,
        dialog: None,
        passkey_prompt: 0,
    };
    s.browsers_listed(Ok(BrowserList {
        support: BrowserSupport { available: true, detail: "/usr/bin/chromium".into() },
        browsers: vec![BrowserInfo {
            workspace_id: "ws_relay".into(),
            running: true,
            tabs: vec![
                tab("tab_mine", "https://dash.cloudflare.com/", "Cloudflare Dashboard", None, 520, 640),
                tab("tab_agent", "https://staging.relay.example.com/settings", "Settings – Relay (staging)", Some("ses_1"), 1280, 800),
            ],
            blocked: vec!["fonts.gstatic.com".into()],
            window: false,
            error: None,
        }],
    }));
    s.show_panel(crate::model::PanelTab::Browser);
    // As the bridge would after the first frame: a page-sized picture on the surface.
    s.web.chosen.insert("ws_relay".into(), "tab_agent".into());
    s.web.attached = Some("tab_agent".into());
    s.web.shown.set_tab(Some("tab_agent".into()));
    let (w, h) = (640u32, 400u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let header = y < 48;
            let (b, g, r) = if header { (0x3a, 0x2a, 0x1f) } else if (x / 160 + y / 100) % 2 == 0 { (0xf4, 0xf4, 0xf4) } else { (0xea, 0xea, 0xea) };
            px.extend_from_slice(&[b, g, r, 255]);
        }
    }
    s.web.shown.show("tab_agent", 1, w, h, px, (1280, 800));
}

/// What ses_1 changed, as the host would send it.
pub const SAMPLE_PATCH: &str = "diff --git a/src/net/backoff.rs b/src/net/backoff.rs
index 3f1c2aa..9d0e4b1 100644
--- a/src/net/backoff.rs
+++ b/src/net/backoff.rs
@@ -1,8 +1,9 @@
 use std::time::Duration;
 
-/// How long to wait before trying again.
+/// How long to wait before trying again, with jitter.
 pub struct Backoff {
     base: Duration,
     attempt: u32,
+    jitter: f32,
 }
 
diff --git a/src/net/mod.rs b/src/net/mod.rs
index 11aa2bb..77cc8dd 100644
--- a/src/net/mod.rs
+++ b/src/net/mod.rs
@@ -1,2 +1,3 @@
 mod client;
-mod retry;
+pub mod retry;
+pub mod backoff;
diff --git a/tests/backoff.rs b/tests/backoff.rs
new file mode 100644
--- /dev/null
+++ b/tests/backoff.rs
@@ -0,0 +1,3 @@
+#[test]
+fn waits_grow() {
+}
";

pub const SAMPLE_FILE: &str = "use std::time::Duration;\n\n/// How long to wait before trying again, with jitter.\npub struct Backoff {\n\tbase: Duration,\n\tattempt: u32,\n\tjitter: f32,\n}\n";

/// The right panel on ses_1's changes, with its files listed too.
fn changes(s: &mut App) {
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 11;
    }
    s.show_panel(crate::model::PanelTab::Changes);
    s.changes_loaded("ses_1", Ok(agenthost_proto::SessionChanges { branch: "agenthost/fix-flaky-resume".into(), base: "3f1c2aa".into(), against: Some("origin/main".into()), patch: SAMPLE_PATCH.into(), truncated: false }));
    let files = ["Cargo.lock", "Cargo.toml", "README.md", "src/lib.rs", "src/main.rs", "src/net/backoff.rs", "src/net/client.rs", "src/net/mod.rs", "src/net/retry.rs", "src/store/db.rs", "tests/backoff.rs"];
    s.files_listed("ses_1", Ok(agenthost_proto::SessionFiles { files: files.iter().map(|f| f.to_string()).collect(), truncated: false }));
    s.browse.tree.expand_all();
}

fn sent_images(s: &mut App) {
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 7;
    }
    let tr = s.transcripts.entry("ses_1".into()).or_default();
    let seq = tr.last_seq;
    let img = |id: &str, name: &str| json!({"attachment_id": id, "name": name, "mime": "image/png", "size": 284_102});
    tr.events.push(ev("ses_1", seq + 1, 60_000, EventType::Prompt, json!({"text": "", "attachments": [img("att_s1", "Pasted image.png")]})));
    tr.events.push(ev("ses_1", seq + 2, 70_000, EventType::Prompt, json!({
        "text": "Same overflow on the settings screen. Log attached.",
        "attachments": [img("att_s2", "Settings.png"), {"attachment_id": "att_s3", "name": "console.log", "mime": "text/plain", "size": 18_200}],
    })));
    tr.last_seq = seq + 2;
    for id in ["att_s1", "att_s2"] {
        let shown = s.image_cache.as_ref().map(|c| crate::model::SentImage::Ready(c.load(crate::brand::APP_ICON_PNG)));
        s.images.insert(id.into(), shown.unwrap_or(crate::model::SentImage::Loading));
    }
}

/// ses_1 with messages sent while the agent works. `fate`: `queued` (two wait behind the
/// running turn), `held` (the turn failed, so they wait for Send Now) or `stopped` (the
/// turn was stopped, so they were not sent).
fn queue(s: &mut App, fate: &str) {
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 15;
    }
    let tr = s.transcripts.entry("ses_1".into()).or_default();
    let seq = tr.last_seq.max(tr.events.last().map(|e| e.seq).unwrap_or(0));
    let said = |text: &str| json!({"text": text, "prompt_id": format!("p-{text}"), "device": "local", "tracked": true});
    let mut rows = vec![
        (EventType::Prompt, said("Run the whole suite twice to be sure.")),
        (EventType::SessionState, json!({"state": "running", "prompt_seq": seq + 1})),
        (EventType::AgentMessage, json!({"text": "Running it twice now."})),
        (EventType::Prompt, said("Then open a pull request.")),
        (EventType::Prompt, said("And tell me how long CI took.")),
    ];
    match fate {
        "held" => rows.push((EventType::TurnEnd, json!({"stop_reason": "error", "error": "the agent's connection dropped", "prompt_seq": seq + 1}))),
        "stopped" => {
            rows.push((EventType::TurnEnd, json!({"stop_reason": "cancelled", "prompt_seq": seq + 1})));
            rows.push((EventType::PromptDropped, json!({"prompt_seq": seq + 4, "prompt_id": "p4", "reason": "stopped"})));
            rows.push((EventType::PromptDropped, json!({"prompt_seq": seq + 5, "prompt_id": "p5", "reason": "stopped"})));
        }
        _ => {}
    }
    for (i, (kind, p)) in rows.into_iter().enumerate() {
        tr.events.push(ev("ses_1", seq + 1 + i as i64, 60_000 + i as i64 * 1_000, kind, p));
    }
    tr.last_seq = tr.events.last().unwrap().seq;
    if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
        x.state = if fate == "queued" { SessionState::Running } else { SessionState::Idle };
        x.queue_paused = fate == "held";
    }
}

/// ses_1 after the agent sent three files: a recording of its browser tab (with its still),
/// a screenshot and a CSV. The pictures are the app icon, as with sent images.
fn agent_files(s: &mut App) {
    session(s);
    s.approvals.clear();
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 13;
    }
    let att = |id: &str, name: &str, mime: &str, size: u64| Attachment { attachment_id: id.into(), name: name.into(), mime: mime.into(), size };
    let files = [
        AgentFile {
            attachment: att("att_rec", "Sign-up flow.mp4", "video/mp4", 4_812_331),
            kind: AgentFileKind::Recording,
            caption: Some("Here is the sign-up flow after the fix: the error banner no longer flashes before the form loads.".into()),
            poster: Some(att("att_rec_poster", "Sign-up flow.jpg", "image/jpeg", 61_204)),
            duration_ms: Some(42_400),
            width: Some(1280),
            height: Some(800),
            tool_call_id: Some("tb1".into()),
        },
        AgentFile {
            attachment: att("att_shot", "Settings at 1280 px.png", "image/png", 284_102),
            kind: AgentFileKind::File,
            caption: Some("The settings screen fits again at 1280 px.".into()),
            poster: None,
            duration_ms: None,
            width: Some(512),
            height: Some(512),
            tool_call_id: Some("tb2".into()),
        },
        AgentFile {
            attachment: att("att_csv", "flaky-runs.csv", "text/csv", 18_200),
            kind: AgentFileKind::File,
            caption: Some("Every CI run of the resume test this week, failures marked.".into()),
            poster: None,
            duration_ms: None,
            width: None,
            height: None,
            tool_call_id: Some("tb3".into()),
        },
    ];
    let tr = s.transcripts.entry("ses_1".into()).or_default();
    let seq = tr.last_seq;
    tr.events.push(ev("ses_1", seq + 1, 60_000, EventType::Prompt, json!({"text": "Show me the sign-up flow working, and the settings screen."})));
    tr.events.push(ev("ses_1", seq + 2, 62_000, EventType::ToolCall, json!({"tool_call_id": "tb0", "name": "Open localhost:5173/signup", "kind": "fetch", "source": "sandbox"})));
    tr.events.push(ev("ses_1", seq + 3, 63_000, EventType::ToolResult, json!({"tool_call_id": "tb0", "status": "completed"})));
    // Each file follows the gateway call that sent it, as the host records them.
    let mut n = seq + 3;
    for (i, f) in files.iter().enumerate() {
        let (at, call) = (70_000 + i as i64 * 2_000, f.tool_call_id.clone().unwrap_or_default());
        tr.events.push(ev("ses_1", n + 1, at, EventType::ToolCall, json!({"tool_call_id": call, "name": "send_file", "tool_name": "agenthost__send_file", "kind": "other", "source": "mcp", "arguments": {"path": f.attachment.name}})));
        tr.events.push(ev("ses_1", n + 2, at + 300, EventType::ToolResult, json!({"tool_call_id": call, "status": "completed"})));
        tr.events.push(ev("ses_1", n + 3, at + 400, EventType::AgentFile, serde_json::to_value(f).unwrap_or_default()));
        n += 3;
    }
    tr.events.push(ev("ses_1", n + 1, 80_000, EventType::TurnEnd, json!({"stop_reason": "end_turn"})));
    tr.last_seq = n + 1;
    for id in ["att_rec_poster", "att_shot"] {
        let shown = s.image_cache.as_ref().map(|c| crate::model::SentImage::Ready(c.load(crate::brand::APP_ICON_PNG)));
        s.images.insert(id.into(), shown.unwrap_or(crate::model::SentImage::Loading));
    }
}

fn pairing(s: &mut App, confirm: bool) {
    base(s);
    s.settings = Some(Tab::Devices);
    s.pairing = Some(Pairing {
        pairing_id: "pair_1".into(),
        qr: "agenthost://pair?v=1&r=wss%3A%2F%2Frelay.example.workers.dev&id=ab7dbd0000000000000000000000000&hk=AAAA&s=BBBB&n=box".into(),
        expires_at: now() + 120_000,
        pending: confirm.then(|| PairingPending { pairing_id: "pair_1".into(), device_name: "Nico's iPhone".into(), short_code: "197 372".into() }),
        done: None,
    });
}

/// "Audit the relay worker": two subagents started together, one done with a report, one
/// still running (4 steps, the last under way, and something it said).
/// The open session's approval as one of the host's own: a pull request or a push.
fn builtin_approval(s: &mut App, tool: &str, force: bool) {
    session(s);
    let sid = s.approvals.first().map(|a| a.session_id.clone()).unwrap_or_default();
    let a = &mut s.approvals[0];
    a.connector_id = BUILTIN_CONNECTOR_ID.into();
    a.connector_name = "AgentOS".into();
    a.tool = tool.into();
    if tool == "run_command" {
        a.summary = Some("Run gh pr edit on this computer".into());
        a.arguments = json!({
            "command": "gh pr edit 6 --body-file -",
            "argv": ["gh", "pr", "edit", "6", "--body-file", "-"],
            "details": "Archiving a session no longer asks first; an Undo toast brings it back for five seconds.",
            "details_label": "Input",
            "reason": "You asked me to update the pull request's description to match the change.",
            "approve_label": "Run", "ask_title": "Run a Command?",
            "note": "Runs with your logins and your access to files, in this session's folder. Run only what you expected.",
            "allow_rule": ["gh", "pr", "edit"], "allow_rule_text": "gh pr edit",
        });
    } else if tool == "create_automation" {
        a.summary = Some("Create the automation \u{201c}Fix failing CI\u{201d}".into());
        a.arguments = json!({
            "command": "gh run list --branch main --limit 1 --json databaseId,conclusion,url --jq '.[] | select(.conclusion==\"failure\") | \"\\(.databaseId) \\(.url)\"'",
            "details": "When: Every 5 minutes (*/5 * * * *)\nFirst: the check below. A session starts only when it prints something.\nAgent: Claude Code · Work\nWithout asking, its runs may: open pull requests, push its own branch\nA run is stopped after 60 minutes.\n\nEach run is asked:\nCI failed on main: {{check.output}}\n\nRead the failing job's log, find the cause and fix it on this branch with a test. Push the branch and open a pull request.",
            "details_label": "Automation",
            "reason": "Looks at CI every five minutes and costs nothing while it is green. I ran the check: it printed nothing, as main is passing.",
            "approve_label": "Create Automation", "ask_title": "Create an Automation?",
            "note": "The check runs on this computer as you, outside the sandbox, with your logins, every time the schedule fires. Approve only a command you understand. It starts agent sessions in this workspace without you there. You can change it, turn it off or delete it under Automations. Because it has a check or may act without asking, it can only be approved on the desktop.",
            "desktop_only": true,
        });
    } else if tool == "create_pull_request" {
        a.summary = Some("Open a pull request \u{201c}Fix the flaky resume test\u{201d} from agenthost/fix-flaky-resume into main".into());
        a.arguments = json!({
            "command": "gh pr create --base main --head agenthost/fix-flaky-resume --title 'Fix the flaky resume test'",
            "title": "Fix the flaky resume test", "base": "main", "head": "agenthost/fix-flaky-resume", "draft": false,
            "details": "The resume test raced the subscription: it could resume before the host had sent the backlog. It now waits for the backlog first.\n\ncargo test -p agenthost-host resume passes 200 runs in a row.",
            "reason": "The fix is pushed; opening the pull request you asked for.",
            "approve_label": "Open Pull Request", "ask_title": "Open a Pull Request?",
            "note": "Posts to GitHub as you, with your GitHub CLI login. Push the branch first.",
        });
    } else {
        let flag = if force { " --force-with-lease" } else { "" };
        a.summary = Some(format!("{} agenthost/fix-flaky-resume to origin", if force { "Force-push" } else { "Push" }));
        a.arguments = json!({
            "command": format!("git push{flag} origin agenthost/fix-flaky-resume"),
            "remote": "origin", "url": "git@github.com:you/agenthost.git",
            "branch": "agenthost/fix-flaky-resume", "force": force,
            "reason": if force { "I rebased the branch on main." } else { "Pushing the fix so I can open the pull request." },
            "approve_label": if force { "Force-Push" } else { "Push" }, "ask_title": "Push?",
            "note": if force { "Replaces the remote branch if nobody else pushed to it since your last fetch. Uses your git credentials. Nothing from the repository runs (its hooks are skipped)." } else { "Uses your git credentials. Nothing from the repository runs (its hooks are skipped)." },
        });
    }
    let aid = a.approval_id.clone();
    if let Some(t) = s.transcripts.get_mut(&sid) {
        for e in t.events.iter_mut() {
            if e.kind == EventType::ApprovalRequested && e.payload["approval_id"] == aid {
                e.payload["connector_id"] = json!(BUILTIN_CONNECTOR_ID);
                e.payload["connector_name"] = json!("AgentOS");
                e.payload["tool"] = json!(tool);
                e.payload["arguments"] = Value::Null;
            }
        }
    }
}

fn subagents(s: &mut App) {
    base(s);
    let sid = "ses_6";
    let t0 = now();
    s.sessions.insert(
        0,
        Session {
            session_id: sid.into(),
            workspace_id: "ws_relay".into(),
            agent: AgentKind::Claude,
            profile_id: Some("prof_work".into()),
            state: SessionState::Running,
            state_reason: None,
            acp_session_id: Some("x".into()),
            title: Some("Audit the relay worker".into()),
            created_at: t0 - 120_000,
            updated_at: t0 - 5_000,
            last_seq: 0,
            archived_at: None,
            worktree: Some(SessionWorktree { path: "/home/nico/.local/share/agenthost/worktrees/ses_6".into(), branch: "agenthost/audit-relay".into() }),
            config_options: config_options(),
            side_questions: true,
            commands: vec![],
            pull_request: None,
            pinned_at: None,
            queue_paused: false,
            allowed_hosts: vec![],
            forked_from: None,
            approval_mode: Default::default(),
            automation_id: None,
        },
    );
    let call = |id: &str, parent: &str, name: &str, kind: &str, args: Value| json!({"tool_call_id": id, "name": name, "kind": kind, "arguments": args, "source": "sandbox", "tool_name": if kind == "execute" { "Bash" } else { "Read" }, "parent_tool_call_id": parent});
    let done = |id: &str, parent: &str, out: &str| json!({"tool_call_id": id, "status": "completed", "output": out, "parent_tool_call_id": parent});
    let read = |p: &str| json!({"file_path": p});
    let report = "Found **2 issues**: the pairing token is compared with `==`, and revoked devices keep their socket for 30 s.\n\n## Findings\n\n1. **Timing-unsafe compare** in `handlers/pair.rs:88`: `if token == expected` leaks the match length. Use `subtle::ConstantTimeEq`.\n2. **Revocation lag** in `handlers/tunnel.rs`: a revoked device's socket stays open until its next 30 s heartbeat. Close it when `device.revoke` lands.\n\nNothing else stood out: every handler checks the session token before it reads the body.";
    let mut evs: Vec<(i64, EventType, Value)> = vec![
        (0, EventType::SessionState, json!({"state": "created"})),
        (1_000, EventType::Prompt, json!({"text": "Check the worker for auth bugs and slow paths."})),
        (4_000, EventType::AgentMessage, json!({"text": "I'll split this up: one agent reviews auth, another profiles the hot paths."})),
        (5_000, EventType::ToolCall, json!({"tool_call_id": "ag1", "name": "Review auth handling", "kind": "other", "tool_name": "Agent", "source": "sandbox", "arguments": {"description": "Review auth handling", "subagent_type": "Explore"}, "subagent": {"description": "Review auth handling", "agent_type": "Explore", "prompt": "Review how relay-worker authenticates devices and sessions: pairing tokens, session tokens, revocation. Report concrete bugs with file and line, and say what you checked that was fine."}})),
        (5_200, EventType::ToolCall, json!({"tool_call_id": "ag2", "name": "Profile the hot paths", "kind": "other", "tool_name": "Agent", "source": "sandbox", "arguments": {"description": "Profile the hot paths", "subagent_type": "general-purpose"}, "subagent": {"description": "Profile the hot paths", "agent_type": "general-purpose", "prompt": "Measure request latency in relay-worker and find the slowest handler."}})),
    ];
    // The auth review: nine steps, then its report.
    let a1 = [
        ("s1", "Read handlers/pair.rs", "read", read("relay-worker/src/handlers/pair.rs")),
        ("s2", "Read handlers/tunnel.rs", "read", read("relay-worker/src/handlers/tunnel.rs")),
        ("s3", "rg -n \"token\" src", "execute", json!({"command": "rg -n \"token\" src"})),
        ("s4", "Read auth.rs", "read", read("relay-worker/src/auth.rs")),
        ("s5", "Read handlers/devices.rs", "read", read("relay-worker/src/handlers/devices.rs")),
        ("s6", "rg -n \"revoke\" src", "execute", json!({"command": "rg -n \"revoke\" src"})),
        ("s7", "Read heartbeat.rs", "read", read("relay-worker/src/heartbeat.rs")),
        ("s8", "Read session.rs", "read", read("relay-worker/src/session.rs")),
        ("s9", "cargo test -p relay-worker auth", "execute", json!({"command": "cargo test -p relay-worker auth"})),
    ];
    for (i, (id, name, kind, args)) in a1.into_iter().enumerate() {
        let at = 7_000 + i as i64 * 7_000;
        evs.push((at, EventType::ToolCall, call(id, "ag1", name, kind, args)));
        evs.push((at + 2_500, EventType::ToolResult, done(id, "ag1", if kind == "execute" { "ok" } else { "(file contents)" })));
        if i == 3 {
            evs.push((at + 3_000, EventType::SubagentMessage, json!({"parent_tool_call_id": "ag1", "text": "The pairing check compares the token with ==. Looking at revocation next."})));
        }
    }
    evs.push((77_000, EventType::ToolResult, json!({"tool_call_id": "ag1", "status": "completed", "output": report})));
    // The profiler: three steps done, a benchmark under way.
    let a2 = [
        ("p1", "Read handlers/tunnel.rs", "read", read("relay-worker/src/handlers/tunnel.rs"), Some("(file contents)")),
        ("p2", "Read handlers/pair.rs", "read", read("relay-worker/src/handlers/pair.rs"), Some("(file contents)")),
        ("p3", "rg -n \"await\" src/handlers", "execute", json!({"command": "rg -n \"await\" src/handlers"}), Some("src/handlers/tunnel.rs:41:    let peer = registry.lookup(&id).await?;\nsrc/handlers/tunnel.rs:57:    sink.send(frame).await?;\nsrc/handlers/pair.rs:30:    let row = db.get(&code).await?;")),
        ("p4", "cargo bench -p relay-worker", "execute", json!({"command": "cargo bench -p relay-worker"}), None),
    ];
    for (i, (id, name, kind, args, out)) in a2.into_iter().enumerate() {
        let at = 80_000 + i as i64 * 6_000;
        evs.push((at, EventType::ToolCall, call(id, "ag2", name, kind, args)));
        if let Some(o) = out {
            evs.push((at + 2_000, EventType::ToolResult, done(id, "ag2", o)));
        }
        if i == 2 {
            evs.push((at + 3_000, EventType::SubagentMessage, json!({"parent_tool_call_id": "ag2", "text": "tunnel.rs awaits the registry lookup on every frame. Benchmarking to see how much it costs."})));
        }
    }
    evs.sort_by_key(|e| e.0);
    let events: Vec<Event> = evs.into_iter().enumerate().map(|(i, (at, kind, p))| ev(sid, i as i64 + 1, at, kind, p)).collect();
    let tr = s.transcripts.entry(sid.into()).or_default();
    tr.last_seq = events.len() as i64;
    tr.events = events;
    s.screen = Screen::Session(sid.into());
}

/// The compact sidebar with everything it shows: a pinned session, a pull request, an
/// automation's run, a long workspace ("Show 6 more") and a host that pins (protocol 8).
fn sidebar(s: &mut App) {
    session(s);
    if let Some(i) = s.info.as_mut() {
        i.protocol_version = 8;
    }
    let t = now();
    let more = [
        ("ses_s1", "Rate-limit the pairing endpoint", SessionState::Running, 540_000),
        ("ses_s2", "Nightly dependency audit", SessionState::Idle, 21_600_000),
        ("ses_s4", "Resume after host restart", SessionState::Failed, 86_400_000),
        ("ses_s5", "Bump rune to e7f3ad9", SessionState::Idle, 90_000_000),
        ("ses_s6", "Collapsible workspace sections", SessionState::Ended, 3 * 86_400_000),
        ("ses_s7", "Host name in the sessions bar", SessionState::Ended, 15 * 86_400_000),
        ("ses_s8", "Device auth tokens", SessionState::Ended, 40 * 86_400_000),
        ("ses_s9", "Relay worker rate limits", SessionState::Ended, 41 * 86_400_000),
        ("ses_s10", "Transcript paging", SessionState::Ended, 50 * 86_400_000),
        ("ses_s11", "Pairing QR contrast", SessionState::Ended, 60 * 86_400_000),
    ];
    let proto = s.sessions.iter().find(|x| x.session_id == "ses_2").cloned().unwrap();
    for (id, title, state, ago) in more {
        s.sessions.push(Session { session_id: id.into(), title: Some(title.into()), state, created_at: t - ago, updated_at: t - ago, worktree: None, ..proto.clone() });
    }
    for x in s.sessions.iter_mut() {
        match x.session_id.as_str() {
            "ses_3" => x.pinned_at = Some(t - 86_400_000),
            "ses_s2" => x.automation_id = Some("auto_deps".into()),
            "ses_s4" => x.state_reason = Some("agent exited (code 1)".into()),
            "ses_s5" => x.pull_request = Some(SessionPullRequest { number: 25, url: "https://github.com/nico/relay/pull/25".into(), state: Some(PullRequestState::Merged) }),
            "ses_s6" => x.pull_request = Some(SessionPullRequest { number: 26, url: "https://github.com/nico/relay/pull/26".into(), state: Some(PullRequestState::Closed) }),
            _ => {}
        }
    }
}

pub const SCENES: &[(&str, fn(&mut App))] = &[
    ("review", |s| {
        session(s);
        if let Some(i) = s.info.as_mut() {
            i.protocol_version = PROTOCOL_VERSION;
        }
        s.decisions = vec![AgentDecision {
            decision_id: "dec_demo_1".into(),
            session_id: "ses_1".into(),
            title: "Pick Noise key-rotation strategy".into(),
            summary: "Rotating transport keys immediately drops iOS background sockets during Wi-Fi to 5G handoff.".into(),
            options: vec![
                DecisionOption {
                    id: "dual_key".into(),
                    label: "Dual-key 60s overlap".into(),
                    summary: "Accept both current and next session key IDs for 60s so mobile frames never drop.".into(),
                    impact: vec!["0ms drop".into(), "+140 LOC".into(), "Proto v14".into()],
                    recommended: true,
                    files: vec!["crates/relay/src/noise.rs".into(), "ios/Transport/NoiseTunnel.swift".into()],
                },
                DecisionOption {
                    id: "fast_0rtt".into(),
                    label: "Fast 0-RTT reconnect".into(),
                    summary: "Buffer unacked frames client-side until a fresh handshake settles.".into(),
                    impact: vec!["~180ms pause".into(), "+42 LOC".into()],
                    recommended: false,
                    files: vec!["crates/relay/src/noise.rs".into()],
                },
            ],
            created_at: 1_700_000_000_000,
            multi_select: false,
            allow_other: true,
            questions: vec![],
        }];
        s.review_pins.insert(
            "ses_1".into(),
            vec![
                ReviewPin {
                    pin_id: "pin_demo_1".into(),
                    session_id: "ses_1".into(),
                    path: "ios/Sync/EventStore.swift".into(),
                    start_line: 42,
                    end_line: 44,
                    snippet: Some("+ current.replaceEvents(incoming.events)".into()),
                    note: "Append delta events beyond current.lastSeq instead of replacing the array.".into(),
                    status: ReviewPinStatus::Queued,
                    applied_seq: None,
                    created_at: 1_700_000_000_100,
                    updated_at: 1_700_000_000_100,
                },
                ReviewPin {
                    pin_id: "pin_demo_2".into(),
                    session_id: "ses_1".into(),
                    path: "ios/Sync/EventStore.swift".into(),
                    start_line: 57,
                    end_line: 59,
                    snippet: Some("+ return events.filter { !$0.isSuperseded }".into()),
                    note: "Use the existing rewoundMask helper instead of filtering inline.".into(),
                    status: ReviewPinStatus::Queued,
                    applied_seq: None,
                    created_at: 1_700_000_000_200,
                    updated_at: 1_700_000_000_200,
                },
            ],
        );
    }),
    ("sidebar", sidebar),
    ("sidebar-search", |s| {
        sidebar(s);
        s.search_open = true;
        s.search.replace_text("auth");
        s.search.focused = true;
    }),
    ("sidebar-collapsed", |s| {
        sidebar(s);
        s.collapsed.insert("ws_notes".into());
        s.collapsed.insert(QUICK_WORKSPACE_ID.into());
    }),
    // Pin and Archive are in every row and show under the pointer (a hover group), so this is
    // the plain sidebar; the tests press the buttons where they are.
    ("sidebar-hover", sidebar),
    ("sidebar-jump", |s| {
        sidebar(s);
        s.jump_held = true;
    }),
    ("session", |s| {
        session(s);
        chip(s);
    }),
    // Two passages of the reply quoted in the message, each with a reply under it.
    ("session-replies", |s| {
        session(s);
        chip(s);
        s.prompt.replace_text("> The test passes locally.\n\nDoes it pass in CI too?\n\n> The flaky part was the sleep before the second poll.\n\nThen remove the sleep.");
    }),
    ("session-long-words", long_words),
    ("session-markdown", markdown),
    ("session-compose", |s| {
        use crate::model::{FileState, PendingFile};
        session(s);
        s.approvals.clear();
        s.voice.as_mut().unwrap().ready = false;
        s.ask_voice_download = true;
        s.prompt = rune::TextEdit::new("Here is the crash from this morning");
        s.files.insert(
            "ses_1".into(),
            vec![
                PendingFile { local_id: 1, name: "crash-report.txt".into(), state: FileState::Ready(Attachment { attachment_id: "att_9".into(), name: "crash-report.txt".into(), mime: "text/plain".into(), size: 18_400 }), preview: None },
                PendingFile { local_id: 2, name: "recording of the bug.mov".into(), state: FileState::Uploading, preview: None },
            ],
        );
    }),
    ("session-voice-download", |s| {
        session(s);
        s.approvals.clear();
        let v = s.voice.as_mut().unwrap();
        v.ready = false;
        v.progress = Some(VoiceProgress { received: 385_000_000, total: 962_406_053 });
        s.mic = crate::model::Mic::Transcribing;
    }),
    ("session-no-sidebar", |s| {
        session(s);
        s.sidebar_open = false;
    }),
    ("session-menu", |s| {
        session(s);
        s.menu = Some(Menu::Session);
    }),
    // The session after a handoff: where the old agent's turns end and the new one's begin.
    ("session-handoff", |s| {
        handoff(s);
        let t = s.transcripts.get_mut("ses_1").unwrap();
        let seq = t.last_seq + 1;
        t.events.push(ev(
            "ses_1",
            seq,
            119_000,
            EventType::AgentChanged,
            json!({"from": {"agent": "claude", "profile_id": "prof_work", "name": "Claude Code · Work"}, "to": {"agent": "codex", "name": "Codex"}, "device": "Nico's iPhone"}),
        ));
        t.last_seq = seq;
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
            x.agent = AgentKind::Codex;
            x.profile_id = None;
        }
    }),
    // The logins the session can be carried on with.
    ("session-handoff-menu", |s| {
        handoff(s);
        s.menu = Some(Menu::Handoff);
    }),
    ("main-menu", |s| {
        session(s);
        s.menu = Some(Menu::Main);
    }),
    ("home", |s| {
        base(s);
        s.screen = Screen::Home;
    }),
    ("home-numbers", home_numbers),
    ("new", |s| {
        session(s);
        s.new_ws = Some("ws_relay".into());
        s.new_agent = Some("prof_work".into());
        s.new_open = true;
    }),
    ("new-other-login", |s| {
        session(s);
        s.new_ws = Some("ws_relay".into());
        s.new_agent = Some("claude".into());
        s.make_default = true;
        s.new_open = true;
    }),
    ("row-menu", |s| {
        session(s);
        s.menu = Some(Menu::Row("ses_3".into(), 120.0, 320.0));
    }),
    ("failed", |s| {
        session(s);
        s.screen = Screen::Session("ses_5".into());
    }),
    ("settings-archived", |s| {
        base(s);
        s.settings = Some(Tab::Archived);
    }),
    ("archived-open", |s| {
        base(s);
        let t = s.transcripts.entry("ses_a1".into()).or_default();
        t.events = vec![
            ev("ses_a1", 1, 0, EventType::SessionState, json!({"state": "created"})),
            ev("ses_a1", 2, 1_000, EventType::Prompt, json!({"text": "Port the CLI's argument parsing to clap 5."})),
            ev("ses_a1", 3, 40_000, EventType::AgentMessage, json!({"text": "Done: the derive macros moved to `#[command]` and `#[arg]`, and `cargo test -p agenthost-cli` passes."})),
            ev("ses_a1", 4, 41_000, EventType::TurnEnd, json!({"stop_reason": "end_turn"})),
            ev("ses_a1", 5, 50_000, EventType::SessionState, json!({"state": "ended", "reason": "archived"})),
        ];
        t.last_seq = 5;
        s.screen = Screen::Session("ses_a1".into());
    }),
    ("new-login-menu", |s| {
        session(s);
        s.new_ws = Some("ws_relay".into());
        s.new_agent = Some("prof_work".into());
        s.new_open = true;
        s.menu = Some(Menu::Login);
    }),
    ("settings-general", |s| {
        base(s);
        s.settings = Some(Tab::General);
    }),
    ("settings-agents", |s| {
        base(s);
        s.settings = Some(Tab::Agents);
        s.sel_agent = Some("prof_work".into());
    }),
    // A host with model gateways: Vercel's key set.
    ("settings-agents-gateways", |s| {
        base(s);
        if let Some(i) = &mut s.info {
            i.protocol_version = 18;
        }
        s.settings = Some(Tab::Agents);
        s.model_gateways = vec![ModelGateway {
            kind: ModelGatewayKind::Vercel,
            display_name: "Vercel AI Gateway".into(),
            key_hint: "…9f2c".into(),
            agents: vec![AgentKind::Opencode],
            created_at: now() - 86_400_000,
            updated_at: now() - 86_400_000,
        }];
    }),
    ("settings-agents-add", |s| {
        base(s);
        s.settings = Some(Tab::Agents);
        s.adding_profile = true;
        s.profile_agent = Some(AgentKind::Claude);
    }),
    ("settings-workspaces", |s| {
        base(s);
        s.settings = Some(Tab::Workspaces);
        s.sel_ws = Some("ws_relay".into());
    }),
    // More extra hosts than one line holds, one of them a long name.
    ("settings-workspaces-hosts", |s| {
        base(s);
        s.settings = Some(Tab::Workspaces);
        s.sel_ws = Some("ws_relay".into());
        if let Some(w) = s.workspaces.iter_mut().find(|w| w.workspace_id == "ws_relay") {
            w.network.custom_hosts = ["docs.rs", "cafe.github.com", "tryhackme.site", "*.tryhackme.site", "vercel.com", "api.stripe.com", "sentry.io", "a-preview-deployment-with-a-very-long-name-7f3a9c21b4d8e6f0a1b2c3d4e5f60718293a4b5c6d7e8f90.eu-central-1.elb.amazonaws.com", "fonts.gstatic.com"]
                .into_iter()
                .map(String::from)
                .collect();
        }
    }),
    // A workspace that has allowed a great many hosts, one site at a time.
    ("settings-workspaces-many-hosts", |s| {
        base(s);
        s.settings = Some(Tab::Workspaces);
        s.sel_ws = Some("ws_relay".into());
        s.expanded.insert("hosts-ws_relay-sentry.io".into());
        if let Some(w) = s.workspaces.iter_mut().find(|w| w.workspace_id == "ws_relay") {
            w.network.custom_hosts = MANY_HOSTS.split_whitespace().map(String::from).collect();
        }
    }),
    ("settings-connectors", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_gh".into());
    }),
    ("install-approval", |s| {
        session(s);
        // Replace the GitHub approval with an install request.
        let sid = s.approvals.first().map(|a| a.session_id.clone()).unwrap_or_default();
        let a = &mut s.approvals[0];
        a.connector_id = BUILTIN_CONNECTOR_ID.into();
        a.connector_name = "AgentOS".into();
        a.tool = "install_tool".into();
        a.summary = Some("Install agent-desktop 1.3.1 with npm, on this computer".into());
        a.arguments = json!({"command": "npm install --global agent-desktop@1.3.1", "manager": "npm", "package": "agent-desktop", "version": "1.3.1", "reason": "You asked me to set up agent-desktop so you can drive desktop apps from the terminal."});
        let aid = a.approval_id.clone();
        if let Some(t) = s.transcripts.get_mut(&sid) {
            for e in t.events.iter_mut() {
                if e.kind == EventType::ApprovalRequested && e.payload["approval_id"] == aid {
                    e.payload["connector_id"] = json!(BUILTIN_CONNECTOR_ID);
                    e.payload["connector_name"] = json!("AgentOS");
                    e.payload["tool"] = json!("install_tool");
                }
            }
        }
    }),
    ("network-approval", |s| {
        session(s);
        // The sandbox asks to reach a host the workspace's rules leave out.
        let sid = s.approvals.first().map(|a| a.session_id.clone()).unwrap_or_default();
        let a = &mut s.approvals[0];
        a.connector_id = BUILTIN_CONNECTOR_ID.into();
        a.connector_name = "AgentOS".into();
        a.tool = "network".into();
        a.summary = Some("Reach auth.openai.com from the sandbox".into());
        a.arguments = json!({"host": "auth.openai.com", "port": 443});
        let aid = a.approval_id.clone();
        if let Some(t) = s.transcripts.get_mut(&sid) {
            for e in t.events.iter_mut() {
                if e.kind == EventType::ApprovalRequested && e.payload["approval_id"] == aid {
                    e.payload["connector_id"] = json!(BUILTIN_CONNECTOR_ID);
                    e.payload["connector_name"] = json!("AgentOS");
                    e.payload["tool"] = json!("network");
                    e.payload["arguments"] = json!({"host": "auth.openai.com", "port": 443});
                }
            }
        }
    }),
    ("pr-approval", |s| builtin_approval(s, "create_pull_request", false)),
    ("command-approval", |s| builtin_approval(s, "run_command", false)),
    // An agent proposes an automation it was asked for in words.
    ("approval-automation", |s| builtin_approval(s, "create_automation", false)),
    ("push-approval", |s| {
        builtin_approval(s, "git_push", false);
        // Pushes ask in this one, to show the card's offer.
        s.builtins[1].policy = ToolPolicy::Ask;
    }),
    ("force-push-approval", |s| {
        builtin_approval(s, "git_push", true);
        s.builtins[1].policy = ToolPolicy::Ask;
    }),
    ("pr-no-ask-toast", |s| {
        builtin_approval(s, "create_pull_request", false);
        s.approvals.clear();
        s.builtins[0].policy = ToolPolicy::Auto;
        let line = s.no_ask_line("create_pull_request");
        s.push_toast(crate::model::ToastKind::Info, line, Some(crate::model::ToastAction::OpenSettings(Tab::Connectors)), std::time::Instant::now());
    }),
    ("settings-builtins", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_gh".into());
        s.conn_builtins = true;
    }),
    ("settings-skills", |s| {
        skills(s);
        s.sel_skill = Some("agents:pdf".into());
        s.skill_contents = Some(SkillContents {
            skill_id: "agents:pdf".into(),
            hash: "9f2c".into(),
            text: "---\nname: pdf\ndescription: Fill in, split and merge PDF files.\nallowed-tools: Bash(python:*), Read\n---\n\n# PDF\n\nUse `scripts/fill_form.py` to fill in a form. Install the reader first:\n\n    pip install pypdf\n".into(),
            files: vec![
                SkillFile { path: "SKILL.md".into(), bytes: 2_140, script: false },
                SkillFile { path: "reference/forms.md".into(), bytes: 9_812, script: false },
                SkillFile { path: "scripts/fill_form.py".into(), bytes: 4_406, script: true },
            ],
            warnings: skill_warnings(),
        });
    }),
    ("settings-skills-approved", |s| {
        skills(s);
        s.sel_skill = Some("agents:seo-audit".into());
    }),
    ("settings-skills-changed", |s| {
        skills(s);
        s.sel_skill = Some("agents:react-best-practices".into());
    }),
    ("settings-workspace-skills", |s| {
        skills(s);
        s.settings = Some(Tab::Workspaces);
        s.sel_ws = Some("ws_relay".into());
    }),
    ("settings-connectors-tools", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_gh".into());
        s.expanded.insert("tools-con_gh".into());
    }),
    ("settings-connectors-add", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.adding_connector = true;
        s.signing_in.insert("con_sp".into(), "https://mcp.sentry.dev/oauth/authorize?response_type=code&client_id=…".into());
    }),
    ("settings-devices", |s| {
        base(s);
        s.settings = Some(Tab::Devices);
    }),
    ("settings-screen", |s| {
        base(s);
        s.settings = Some(Tab::Devices);
        s.screen_share = Some(ScreenStatus {
            policy: ScreenPolicy { enabled: true, allow_control: true },
            installed: true,
            modes: vec![
                ScreenModeInfo { mode: ScreenMode::Desktop, available: true, detail: "Hyprland (wayland-1)".into() },
                ScreenModeInfo { mode: ScreenMode::Browser, available: true, detail: "chromium in a separate 1280x800 desktop".into() },
            ],
            outputs: vec![],
            running: Some(ScreenRunning { mode: ScreenMode::Browser, control: true, started_at: now() - 90_000, started_by: "Nico's iPhone".into(), viewers: 1, output: None }),
            error: None,
        });
    }),
    ("pairing", |s| pairing(s, false)),
    ("pairing-confirm", |s| pairing(s, true)),
    // This app pairing with a remote host: the form, then the code to compare.
    ("pair-remote", |s| {
        base(s);
        s.settings = Some(Tab::General);
        s.pair_remote = Some(PairRemote {
            payload: rune::TextEdit::new("agenthost://pair?v=1&r=wss%3A%2F%2Frelay.example.com&id=relay_7a3f&hk=%E2%80%A6&s=%E2%80%A6&n=workstation"),
            name: rune::TextEdit::new("Desktop on laptop"),
            code: None,
            error: None,
            busy: false,
            attempt: 0,
        });
    }),
    ("pair-remote-code", |s| {
        base(s);
        s.settings = Some(Tab::General);
        s.pair_remote = Some(PairRemote {
            payload: rune::TextEdit::new("agenthost://pair?v=1&r=wss%3A%2F%2Frelay.example.com&id=relay_7a3f&hk=%E2%80%A6&s=%E2%80%A6&n=workstation"),
            name: rune::TextEdit::new("Desktop on laptop"),
            code: Some("314 159".into()),
            error: None,
            busy: true,
            attempt: 0,
        });
    }),
    // Connected as a paired device: the host's settings are read-only here.
    ("settings-general-remote", |s| {
        base(s);
        s.settings = Some(Tab::General);
        s.link_remote = true;
        s.admin = false;
        s.remote_host = Some("workstation".into());
    }),
    ("settings-devices-remote", |s| {
        base(s);
        s.settings = Some(Tab::Devices);
        s.link_remote = true;
        s.admin = false;
        s.remote_host = Some("workstation".into());
    }),
    ("shortcuts", |s| {
        session(s);
        s.shortcuts_open = true;
    }),
    ("offline", |s| {
        session(s);
        s.conn = Conn::Down("connect to host at /run/user/1000/agenthost/host.sock: No such file or directory".into());
    }),
    // Two subagents started together: one done, one running.
    ("subagents", subagents),
    // The agent panel on the running one, and on the finished one with its report.
    ("subagents-panel-running", |s| {
        subagents(s);
        s.open_agent("ses_6", "ag2");
    }),
    ("subagents-panel-done", |s| {
        subagents(s);
        s.open_agent("ses_6", "ag1");
    }),
    // A step opened in the panel.
    ("subagents-panel-step", |s| {
        subagents(s);
        s.open_agent("ses_6", "ag2");
        s.expanded.insert("p3".into());
    }),
    ("side-panel", |s| {
        session(s);
        s.approvals.clear();
        side(s);
    }),
    ("terminal", terminal),
    ("browser", browser),
    // No tab open yet: an address bar and what the browser is for.
    ("browser-empty", |s| {
        browser(s);
        s.web.browsers.clear();
        s.web.chosen.clear();
        s.web.attached = None;
        s.web.shown.set_tab(None);
        s.screen = Screen::Home;
        // Opened here: the panel is open where it was opened, not everywhere.
        s.show_panel(crate::model::PanelTab::Browser);
    }),
    // A host without Chromium says what to install.
    ("browser-missing", |s| {
        browser(s);
        s.web.support = Some(agenthost_proto::BrowserSupport { available: false, detail: "No Chromium-based browser found. Install chromium (or Google Chrome).".into() });
    }),
    // Through the relay there is no browser: the tab says why.
    ("browser-remote", |s| {
        browser(s);
        s.admin = false;
    }),
    ("changes", changes),
    ("changes-split", |s| {
        changes(s);
        s.browse.diff.set_mode(rune_kit::diff::DiffMode::Split);
        s.panel_w = Some(900.0);
    }),
    ("files", |s| {
        changes(s);
        s.show_panel(crate::model::PanelTab::Files);
    }),
    ("file-open", |s| {
        changes(s);
        s.open_file("src/net/backoff.rs");
        s.file_read("ses_1", "src/net/backoff.rs", Ok(agenthost_proto::SessionFile { path: "src/net/backoff.rs".into(), size: 140, text: Some(SAMPLE_FILE.into()), truncated: false, mime: Some("text/plain".into()) }));
    }),
    // The terminal stays beside whatever screen is open.
    ("terminal-home", |s| {
        terminal(s);
        s.screen = Screen::Home;
    }),
    // A session with side questions: the panel has both tabs.
    ("terminal-side", |s| {
        terminal(s);
        side(s);
        s.panel_tab = crate::model::PanelTab::Terminal;
    }),
    // A shell that could not start keeps its tab and says how it ended.
    ("terminal-ended", |s| {
        terminal(s);
        s.terminal_sample("term_3", "/home/nico", 500, Some(agenthost_proto::TerminalExit { code: Some(127), signal: None }), "zsh: command not found: starship\r\n");
        s.select_terminal("term_3");
    }),
    // Through the relay there is no terminal: the tab says why.
    ("terminal-remote", |s| {
        terminal(s);
        s.admin = false;
    }),
    ("side-panel-pending", |s| {
        session(s);
        s.approvals.clear();
        side(s);
        s.side_pending.insert("ses_1".into(), "Which tests touch the relay?".into());
    }),
    ("composer-pickers", |s| {
        session(s);
        s.approvals.clear();
        s.prompt = rune::TextEdit::new("Now make the timeout configurable");
    }),
    ("composer-picker-open", |s| {
        session(s);
        s.approvals.clear();
        s.menu = Some(Menu::Model);
    }),
    // The composer at rest: nothing typed, so Send is dimmed.
    ("composer", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
    }),
    // While the agent works an empty composer's button stops the turn.
    ("composer-working", |s| {
        session(s);
        s.approvals.clear();
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
            x.state = SessionState::Running;
        }
    }),
    // Just sent, the host not yet answered: the message shows at once, "Working…" under it.
    ("session-sent", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        s.transcripts.entry("ses_1".into()).or_default().pending.push(crate::model::PendingPrompt {
            prompt_id: "p_demo".into(),
            payload: json!({"text": "Now make the timeout configurable"}),
        });
    }),
    // A session without model settings: no chip, the shortcut hint instead.
    ("composer-no-model", |s| {
        session(s);
        s.screen = Screen::Session("ses_3".into());
    }),
    ("model-popover", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        s.menu = Some(Menu::Model);
    }),
    // The effort knob mid-drag, on Max (the setting changes on release).
    ("model-popover-drag", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        s.menu = Some(Menu::Model);
        s.effort_drag = Some(3);
    }),
    ("composer-slash", |s| {
        session(s);
        s.approvals.clear();
        s.prompt = rune::TextEdit::new("/");
        s.prompt.focused = true;
    }),
    ("composer-paste", |s| {
        use crate::model::{FileState, PendingFile};
        session(s);
        s.approvals.clear();
        // Each pasted image shows a picture of itself.
        let pic = || s.image_cache.as_ref().map(|c| c.load(crate::brand::APP_ICON_PNG));
        let (p1, p2) = (pic(), pic());
        s.files.insert(
            "ses_1".into(),
            vec![
                PendingFile { local_id: 1, name: "Pasted image.png".into(), state: FileState::Ready(Attachment { attachment_id: "att_p1".into(), name: "Pasted image.png".into(), mime: "image/png".into(), size: 284_102 }), preview: p1 },
                PendingFile { local_id: 2, name: "Pasted image 2.png".into(), state: FileState::Uploading, preview: p2 },
            ],
        );
    }),
    // A message with only a screenshot (another image and a file with a question), shown
    // as pictures; `sent-image-viewer` opens the first.
    // Messages sent while the agent works: queued behind the turn, held back after a turn
    // that failed, and not sent after Stop.
    ("session-queue", |s| queue(s, "queued")),
    ("session-queue-held", |s| queue(s, "held")),
    ("session-queue-stopped", |s| queue(s, "stopped")),
    ("sent-images", sent_images),
    ("sent-image-viewer", |s| {
        sent_images(s);
        s.viewing = Some("att_s1".into());
    }),
    // Files the agent sent: a recording, a screenshot and a CSV; `agent-files-downloads`
    // has the recording downloading, the screenshot saved and the CSV failed.
    ("agent-files", agent_files),
    ("agent-files-downloads", |s| {
        use crate::agentfile::Download;
        agent_files(s);
        let home = std::env::var("HOME").unwrap_or_default();
        s.downloads.insert("att_rec".into(), Download::Fetching { name: "Sign-up flow.mp4".into(), done: 1_572_864, size: 4_812_331 });
        s.downloads.insert("att_shot".into(), Download::Saved(format!("{home}/Downloads/AgentOS/Settings at 1280 px.png").into()));
        s.downloads.insert("att_csv".into(), Download::Failed("the connection to the host closed".into()));
    }),
    ("connector-search", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.adding_connector = true;
        s.conn_search = rune::TextEdit::new("issues");
        s.search_query = "issues".into();
        s.suggestions = suggestions();
    }),
    ("connector-search-empty", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.adding_connector = true;
        s.conn_search.focused = true;
    }),
    ("connector-add-url", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.adding_connector = true;
        s.add_manual = true;
        s.conn_url = rune::TextEdit::new("https://mcp.example.com/mcp");
        s.conn_name = rune::TextEdit::new("project-x");
    }),
    ("connector-rename", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_sw".into());
        s.renaming = Some("con_sw".into());
        s.rename = rune::TextEdit::new("work");
        s.rename.focused = true;
    }),
    ("connector-rename-error", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_sw".into());
        s.renaming = Some("con_sw".into());
        s.rename = rune::TextEdit::new("GitHub");
        s.rename_error = Some(("con_sw".into(), "Another connector is already called GitHub: its tools would clash.".into()));
    }),
    ("connector-detail", |s| {
        base(s);
        s.settings = Some(Tab::Connectors);
        s.sel_conn = Some("con_sw".into());
    }),
    ("toasts", |s| {
        session(s);
        s.screen = Screen::Session("ses_2".into());
        let now = std::time::Instant::now();
        s.push_toast(crate::model::ToastKind::Info, "Signed in to Sentry (work). 2 tools available.".into(), None, now);
        s.push_toast(crate::model::ToastKind::Error, "Send prompt failed: the session is not running".into(), None, now);
        let a = s.approvals[0].clone();
        let line = s.approval_line(&a);
        s.push_toast(crate::model::ToastKind::Approval, line, Some(crate::model::ToastAction::ShowApproval { session_id: a.session_id, approval_id: a.approval_id }), now);
    }),
    // The header: the session's own title over login · workspace · branch.
    ("header-titled", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
    }),
    // A quick task before its first message: "New session" over the login and quick tasks.
    ("header-quick-untitled", |s| {
        session(s);
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_q") {
            x.title = None;
        }
        s.screen = Screen::Session("ses_q".into());
    }),
    // A session in a git workspace before its first message: "New session", the branch beside the login.
    ("header-untitled", |s| {
        session(s);
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_2") {
            x.title = None;
        }
        s.screen = Screen::Session("ses_2".into());
    }),
    // An ended session keeps its workspace and branch in the header.
    ("header-ended", |s| {
        session(s);
        s.approvals.clear();
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
            x.state = SessionState::Ended;
        }
    }),
    // Rename Session…: the header's title is a field.
    ("rename-session", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        s.start_session_rename();
        s.title_edit = rune::TextEdit::new("Fix the flaky resume test on CI");
        s.title_edit.focused = true;
    }),
    // The ⋯ menu with Rename Session… and Copy Branch Name.
    ("session-menu-rename", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        s.menu = Some(Menu::Session);
    }),
    // A model called "Default (recommended)": the chip says Default.
    ("composer-default-model", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        if let Some(o) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1").and_then(|x| x.config_options.iter_mut().find(|o| o.id == "model")) {
            o.current_value = "default".into();
        }
    }),
    ("composer-default-model-open", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        if let Some(o) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1").and_then(|x| x.config_options.iter_mut().find(|o| o.id == "model")) {
            o.current_value = "default".into();
        }
        s.menu = Some(Menu::Model);
    }),
    // Copying the branch from the header.
    ("copied-branch", |s| {
        session(s);
        s.approvals.clear();
        idle(s, "ses_1");
        s.notice = Some("Copied branch name".into());
    }),
    // Automations: the nightly upgrade with its runs, the Sentry webhook with its last
    // delivery, and none yet.
    ("automations", |s| automations_screen(s, "auto_deps")),
    // Notes: one open in the editor (with the sessions started from it), done ones shown,
    // a new one being written, Start Session's sheet, Delete's question, an older host.
    ("notes", notes),
    ("notes-session", |s| {
        notes(s);
        s.select_note("note_oauth");
        s.notes_show_done = true;
    }),
    ("notes-new", |s| {
        notes(s);
        s.new_note(Some("ws_demo"));
        s.note_edit.replace_text("Show the relay's latency in Settings\nNext to Connected.");
    }),
    ("notes-start", |s| {
        notes(s);
        s.start_from_note("note_rate");
    }),
    ("notes-confirm-delete", |s| {
        notes(s);
        s.confirm_delete_note = Some("note_rate".into());
    }),
    ("notes-old-host", |s| {
        notes(s);
        if let Some(i) = s.info.as_mut() {
            i.protocol_version = 8;
        }
    }),
    // Memory: relay's Brief + Topic Pages, History changelog + diff, Brief/Topic editors,
    // Delete confirmation, empty state, no search match, older host, and in-session chip + Undo.
    ("memory", memory),
    ("memory-history", |s| {
        memory(s);
        s.mem.tab = crate::memory::MemTab::History;
        s.mem.expanded_revs.insert("mrev_con1".into());
    }),
    ("memory-edit-brief", |s| {
        memory(s);
        s.edit_memory_brief();
    }),
    ("memory-edit-topic", |s| {
        memory(s);
        s.edit_memory_topic("testing-ci");
    }),
    ("memory-new-topic", |s| {
        memory(s);
        s.new_memory_topic();
        s.mem.edit_title.replace_text("Releases");
        s.mem.edit_summary.replace_text("Release schedule and branch rules");
        s.mem.edit_body.replace_text("Releases are cut from main on Fridays.");
    }),
    ("memory-confirm-delete", |s| {
        memory(s);
        s.mem.confirm_delete = Some("testing-ci".into());
    }),
    ("memory-empty", |s| {
        memory(s);
        s.mem.ws = Some("ws_notes".into());
        s.mem.pages = MemoryPagesResult::default();
    }),
    ("memory-no-match", |s| {
        memory(s);
        s.mem.search.replace_text("kubernetes");
        s.mem.pages = MemoryPagesResult::default();
    }),
    ("memory-old-host", |s| {
        memory(s);
        if let Some(i) = s.info.as_mut() {
            i.protocol_version = 26;
        }
    }),
    ("memory-session", memory_session),
    ("settings-workspace-memory", |s| {
        memory(s);
        s.settings = Some(Tab::Workspaces);
        s.sel_ws = Some("ws_relay".into());
    }),
    ("memory-session-undone", |s| {
        memory_session(s);
        s.mem.undone.insert("mrev_staging".into());
    }),
    ("automations-webhook", |s| automations_screen(s, "auto_sentry")),
    // A check that keeps finding nothing: no runs, and the screen says it looked.
    ("automation-check", automation_with_check),
    ("automation-edit-check", |s| {
        automation_with_check(s);
        s.edit_automation("auto_ci");
    }),
    // New Automation on a host whose agents can set one up: "Describe it" comes first.
    ("automation-describe", |s| {
        automation_with_check(s);
        s.new_automation();
        s.draft.describe = rune::TextEdit::new("Every 5 minutes, see if CI on main failed. If it did, find out why and open a pull request with the fix.");
    }),
    ("automations-empty", |s| {
        base(s);
        s.automations.clear();
        s.screen = Screen::Automations;
    }),
    // A new schedule automation: a preset, the host's check, the example prompts.
    ("automation-new", |s| {
        automations_screen(s, "auto_deps");
        s.new_automation();
        s.draft.preset = crate::model::Preset::Weekdays;
        s.draft.time = rune::TextEdit::new("07:30");
        s.draft.check = Some(ScheduleCheck { error: None, text: Some("Weekdays at 07:30".into()), next: vec![now() + 9 * 3_600_000, now() + 33 * 3_600_000, now() + 57 * 3_600_000] });
    }),
    // A cron the host refuses.
    ("automation-new-cron-error", |s| {
        automations_screen(s, "auto_deps");
        s.new_automation();
        s.draft.preset = crate::model::Preset::Custom;
        s.draft.cron = rune::TextEdit::new("0 25 * * *");
        s.draft.check = Some(ScheduleCheck { error: Some("hour 25 is out of range (0 to 23)".into()), text: None, next: vec![] });
    }),
    // A new Sentry webhook: its preset prompt, and no URL until it's saved.
    ("automation-new-webhook", |s| {
        automations_screen(s, "auto_deps");
        s.new_automation();
        s.draft_set_trigger(crate::model::TriggerKind::Webhook);
        s.draft.name = rune::TextEdit::new("Investigate Sentry alerts");
    }),
    ("automation-edit", |s| edit_automation(s, "auto_deps")),
    ("automation-edit-webhook", |s| {
        edit_automation(s, "auto_sentry");
        s.draft.advanced = true;
    }),
    ("automation-picker", |s| {
        edit_automation(s, "auto_deps");
        s.menu = Some(Menu::Pick("auto-preset"));
    }),
    ("automation-confirm-delete", |s| {
        automations_screen(s, "auto_deps");
        s.confirm_delete_auto = Some("auto_deps".into());
    }),
    ("automation-confirm-rotate", |s| {
        automations_screen(s, "auto_sentry");
        s.confirm_rotate = Some("auto_sentry".into());
    }),
    ("offline-home", |s| {
        base(s);
        s.screen = Screen::Home;
        s.conn = Conn::Down("connect to host at /run/user/1000/agenthost/host.sock: No such file or directory".into());
    }),
    // A laptop that has paired before: the offline screen offers its host.
    ("offline-remote-home", |s| {
        base(s);
        s.screen = Screen::Home;
        s.conn = Conn::Down("connect to host at /run/user/1000/agenthost/host.sock: No such file or directory".into());
        s.remote_host = Some("workstation".into());
    }),
    // Paired but the host is asleep: the remote side of the same screen.
    ("offline-remote", |s| {
        session(s);
        s.conn = Conn::Down("the host is offline (code 4404)".into());
        s.link_remote = true;
        s.remote_host = Some("workstation".into());
    }),
];

/// The hosts one real project had allowed, for `settings-workspaces-many-hosts`.
const MANY_HOSTS: &str = "cafe.github.com tryhackme.site staging.tryhackme.site vercel.com *.tryhackme.site accounts.google.com py8fhxnkzwtsqdo9.public.blob.vercel-storage.com o205439.ingest.sentry.io \
    images.ctfassets.net www.google.com o205439.ingest.us.sentry.io assets.vercel.com lishhsx6kmthaacj.public.blob.vercel-storage.com cdn.jsdelivr.net ejiidnob33g9ap1r.public.blob.vercel-storage.com \
    unpkg.com cdp.vercel.com vercel.fides-cdn.ethyca.com fly.customer.io cdp-prod-us-base-hydra-assets-us.customer.io cdp-prod-us-cio-hydra-assets-us.customer.io us.fly.customer.io \
    www.googletagmanager.com fonts.googleapis.com cdp.customer.io o38230.ingest.sentry.io fonts.gstatic.com region1.analytics.google.com px.ads.linkedin.com px4.ads.linkedin.com \
    connect.facebook.net www.google-analytics.com bat.bing.com bat.bing.net www.clarity.ms www.facebook.com scripts.clarity.ms snap.licdn.com www.redditstatic.com b.clarity.ms alb.reddit.com \
    pixel-config.reddit.com github.githubassets.com collector.github.com passwordsleakcheck-pa.googleapis.com content-autofill.googleapis.com clients2.google.com update.googleapis.com \
    redirector.gvt1.com api.knock.app js.stripe.com www.vercel-status.com assets.customer.io tryhackme.chilipiper.com kit.fontawesome.com o4507096022450176.ingest.de.sentry.io www.gstatic.com \
    widget.intercom.io js.hsforms.net cdn.growthbook.io assets.tryhackme.com cdn-images.tryhackme.com vercel.live googletagmanager.com js.intercomcdn.com js.hs-scripts.com analytics.ahrefs.com \
    api-iam.intercom.io js.hs-banner.com js.hsadspixel.net js.hs-analytics.net js.hubspot.com yf-b498ef1790e74b69af7f2475cece9e0e.ecs.us-west-2.on.aws snofje0za8n8.cloud.run api.hubapi.com \
    cta-service-cms2.hubspot.com region1.google-analytics.com pagead2.googlesyndication.com perf-na1.hsforms.com track.hubspot.com nexus-websocket-a.intercom.io downloads.intercomcdn.com \
    ka-p.fontawesome.com code.gist.build track-eu.customer.io rr9---sn-bvvbaxivnuxqabp-5hne.gvt1.com googleads.g.doubleclick.net www.googleadservices.com stats.g.doubleclick.net \
    ad.doubleclick.net www.google.nl utt.impactcdn.com static.hotjar.com script.hotjar.com shop.pe ws.hotjar.com content.hotjar.io d2mjzob2nc713b.cloudfront.net app.shop.pe \
    consumer.cloud.gist.build addshoppers.s3.amazonaws.com shopper.shop.pe manage.safeopt.com";
