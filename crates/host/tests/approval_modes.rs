//! Approval modes (protocol 22): a session can ask less, or run everything
//! without asking but what still asks (force-push, logins and secrets by
//! default). The first Run everything on a host needs the warning confirmed.

mod common;

use agenthost_proto::jsonrpc::codes;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use common::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const T: Duration = Duration::from_secs(20);

/// A fake program that logs its arguments.
fn fake_program(dir: &Path, name: &str) -> PathBuf {
    let bin = dir.join("programs");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join(format!("{name}-log.txt"));
    let script = format!("#!/bin/sh\necho \"args: $@\" >> '{}'\n", log.display());
    let p = bin.join(name);
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    log
}

fn ran(log: &Path, args: &str) -> bool {
    std::fs::read_to_string(log).unwrap_or_default().contains(&format!("args: {args}"))
}

#[tokio::test]
async fn run_everything_runs_without_asking_except_what_still_asks() {
    let dir = short_tempdir();
    let bash_log = fake_program(dir.path(), "bash");
    let gh_log = fake_program(dir.path(), "gh");
    let mut cfg = test_config(dir.path());
    cfg.install_bin_dir = Some(dir.path().join("programs"));
    let th = TestHost::start_in(dir, cfg).await;

    let (c, mut n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let sid = c.create_session(&ws, AgentKind::Fake).await.unwrap().session_id;
    wait_state(&c, &sid, SessionState::Idle, T).await;
    c.subscribe(&sid, 0).await.unwrap();
    let mode = |v: &serde_json::Value| serde_json::from_value::<Session>(v.clone()).unwrap().approval_mode;

    let s: Session = c.call(m::SESSION_GET, json!({"session_id": sid})).await.unwrap();
    assert_eq!(s.approval_mode, ApprovalMode::Ask, "sessions start asking");
    let st: ApprovalSettings = c.call(m::APPROVAL_SETTINGS, json!({})).await.unwrap();
    assert_eq!(st, ApprovalSettings { still_ask: StillAsk::default(), run_everything_confirmed: false });

    // In Ask, a shell asks.
    let deploy = r#"mcp agenthost__run_command {"command":["bash","deploy"],"reason":"x"}"#;
    c.prompt(&sid, deploy).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, |e| e.kind == EventType::ApprovalRequested).await;
    let id = ev.last().unwrap().payload["approval_id"].clone();
    c.request(m::APPROVAL_RESPOND, json!({"approval_id": id, "decision": "deny"})).await.unwrap();
    collect_until(&mut n, T, turn_end).await;
    assert!(!ran(&bash_log, "deploy"));

    // The first Run everything needs the warning confirmed.
    let e = c
        .request(m::SESSION_SET_APPROVAL_MODE, json!({"session_id": sid, "mode": "run_everything"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, codes::CONFIRMATION_REQUIRED);
    let s: Session = c.call(m::SESSION_GET, json!({"session_id": sid})).await.unwrap();
    assert_eq!(s.approval_mode, ApprovalMode::Ask);
    let r = c
        .request(m::SESSION_SET_APPROVAL_MODE, json!({"session_id": sid, "mode": "run_everything", "confirmed": true}))
        .await
        .unwrap();
    assert_eq!(mode(&r), ApprovalMode::RunEverything);
    let st: ApprovalSettings = c.call(m::APPROVAL_SETTINGS, json!({})).await.unwrap();
    assert!(st.run_everything_confirmed);

    // Now the shell runs straight away, and its result says why.
    c.prompt(&sid, deploy).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(!ev.iter().any(|e| e.kind == EventType::ApprovalRequested));
    let result = ev.iter().find(|e| e.kind == EventType::ToolResult && e.payload["name"] == "run_command").unwrap();
    assert_eq!(result.payload["status"], "completed", "{}", result.payload["output"]);
    assert_eq!(result.payload["ran_without_asking"], true);
    assert!(ran(&bash_log, "deploy"));

    // A login command still asks, also through a shell.
    for (cmd, log, args) in [
        (r#"mcp agenthost__run_command {"command":["gh","auth","token"],"reason":"x"}"#, &gh_log, "auth token"),
        (r#"mcp agenthost__run_command {"command":["bash","-c","gh auth token"],"reason":"x"}"#, &bash_log, "-c gh auth token"),
    ] {
        c.prompt(&sid, cmd).await.unwrap();
        let (ev, _) = collect_until(&mut n, T, |e| e.kind == EventType::ApprovalRequested).await;
        let id = ev.last().unwrap().payload["approval_id"].clone();
        c.request(m::APPROVAL_RESPOND, json!({"approval_id": id, "decision": "deny"})).await.unwrap();
        collect_until(&mut n, T, turn_end).await;
        assert!(!ran(log, args), "{args}");
    }

    // Unless the user lets logins run too.
    let st: ApprovalSettings = c
        .call(m::APPROVAL_SET_STILL_ASK, json!({"force_push": true, "secrets": false, "install": false}))
        .await
        .unwrap();
    assert!(!st.still_ask.secrets);
    c.prompt(&sid, r#"mcp agenthost__run_command {"command":["gh","auth","token"],"reason":"x"}"#).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, turn_end).await;
    assert!(!ev.iter().any(|e| e.kind == EventType::ApprovalRequested));
    assert!(ran(&gh_log, "auth token"));

    // Ask less doesn't cover commands.
    let r = c.request(m::SESSION_SET_APPROVAL_MODE, json!({"session_id": sid, "mode": "ask_less"})).await.unwrap();
    assert_eq!(mode(&r), ApprovalMode::AskLess);
    c.prompt(&sid, r#"mcp agenthost__run_command {"command":["bash","again"],"reason":"x"}"#).await.unwrap();
    let (ev, _) = collect_until(&mut n, T, |e| e.kind == EventType::ApprovalRequested).await;
    let id = ev.last().unwrap().payload["approval_id"].clone();
    c.request(m::APPROVAL_RESPOND, json!({"approval_id": id, "decision": "deny"})).await.unwrap();
    collect_until(&mut n, T, turn_end).await;
    assert!(!ran(&bash_log, "again"));

    // Once confirmed on this host, Run everything just switches.
    let r = c.request(m::SESSION_SET_APPROVAL_MODE, json!({"session_id": sid, "mode": "run_everything"})).await.unwrap();
    assert_eq!(mode(&r), ApprovalMode::RunEverything);
    let r = c.request(m::SESSION_SET_APPROVAL_MODE, json!({"session_id": sid, "mode": "ask"})).await.unwrap();
    assert_eq!(mode(&r), ApprovalMode::Ask);
    let listed: Vec<Session> = c.call(m::SESSION_LIST, json!({})).await.unwrap();
    assert_eq!(listed.iter().find(|s| s.session_id == sid).unwrap().approval_mode, ApprovalMode::Ask);

    let audit = std::fs::read_to_string(th.host.ctx.cfg.logs_dir().join("audit.jsonl")).unwrap();
    assert!(audit.contains("session.approval_mode") && audit.contains("\"by_mode\":true"), "{audit}");
}

/// The same rules for setting the mode, in process (no socket needed).
#[tokio::test]
async fn setting_the_mode_needs_one_confirmation_per_host_and_never_for_automation_runs() {
    use agenthost_host::Host;
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    let dir = tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap();
    let host = Host::open(test_config(dir.path())).unwrap();
    let session = |id: &str, automation: Option<&str>| Session {
        session_id: id.into(),
        workspace_id: "ws_x".into(),
        agent: AgentKind::Fake,
        profile_id: None,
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
        automation_id: automation.map(str::to_string),
        state: SessionState::Idle,
        state_reason: None,
        acp_session_id: None,
        title: None,
        created_at: 1,
        updated_at: 1,
        last_seq: 0,
    };
    host.ctx
        .store
        .workspace_insert(&Workspace {
            workspace_id: "ws_x".into(),
            name: "x".into(),
            path: dir.path().display().to_string(),
            kind: WorkspaceKind::Folder,
            network: NetworkProfile::default(),
            connectors: vec![],
            skills: Default::default(),
            memory: Default::default(),
            created_at: 0,
            default_agent: None,
            default_profile_id: None,
        })
        .unwrap();
    host.ctx.store.session_insert(&session("ses_a", None)).unwrap();
    host.ctx.store.session_insert(&session("ses_b", None)).unwrap();
    host.ctx.store.session_insert(&session("ses_run", Some("aut_1"))).unwrap();
    let set = |id: &str, mode: ApprovalMode, confirmed: bool| {
        host.sessions.set_approval_mode(&SessionApprovalModeParams { session_id: id.into(), mode, confirmed })
    };

    assert_eq!(set("ses_a", ApprovalMode::RunEverything, false).unwrap_err().code, codes::CONFIRMATION_REQUIRED);
    assert_eq!(set("ses_a", ApprovalMode::AskLess, false).unwrap().approval_mode, ApprovalMode::AskLess, "ask less needs no warning");
    assert_eq!(set("ses_a", ApprovalMode::RunEverything, true).unwrap().approval_mode, ApprovalMode::RunEverything);
    // Another session on the same host: no warning again.
    assert_eq!(set("ses_b", ApprovalMode::RunEverything, false).unwrap().approval_mode, ApprovalMode::RunEverything);
    // Stored with the session.
    assert_eq!(host.ctx.store.session_get("ses_a").unwrap().unwrap().approval_mode, ApprovalMode::RunEverything);
    assert_eq!(set("ses_a", ApprovalMode::Ask, false).unwrap().approval_mode, ApprovalMode::Ask);
    // Automation runs ask as their automation says.
    assert_eq!(set("ses_run", ApprovalMode::RunEverything, true).unwrap_err().code, codes::INVALID_STATE);
    assert_eq!(set("ses_run", ApprovalMode::Ask, false).unwrap().approval_mode, ApprovalMode::Ask);
    assert_eq!(set("ses_nope", ApprovalMode::Ask, false).unwrap_err().code, codes::NOT_FOUND);
}
