//! The slash commands an agent tells of (ACP `available_commands_update`,
//! its skills among them), kept on the session for clients to offer. Driven
//! in process, without the host's socket.

mod common;

use agenthost_host::bus::BusMsg;
use agenthost_host::Host;
use agenthost_proto::*;
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(30);

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

fn open(root: &std::path::Path, env: &[(&str, &str)]) -> Arc<Host> {
    let mut cfg = common::test_config(root);
    cfg.agent_env_overrides.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let host = Host::open(cfg).unwrap();
    let work = root.join("ws");
    std::fs::create_dir_all(&work).unwrap();
    host.ctx
        .store
        .workspace_insert(&Workspace {
            workspace_id: "ws".into(),
            name: "ws".into(),
            path: work.display().to_string(),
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
    host
}

async fn create(host: &Arc<Host>) -> String {
    let p = SessionCreateParams { workspace_id: "ws".into(), agent: AgentKind::Fake, profile_id: None, title: None, note_id: None };
    host.sessions.create(p, None).await.unwrap().session_id
}

async fn until(host: &Host, sid: &str, what: &str, done: impl Fn(&Session) -> bool) -> Session {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let s = host.ctx.store.session_get(sid).unwrap().unwrap();
        if done(&s) {
            return s;
        }
        assert!(tokio::time::Instant::now() < deadline, "waiting for {what}: {s:#?}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test]
async fn the_agents_slash_commands_reach_clients_with_its_skills() {
    let dir = tempdir();
    let host = open(dir.path(), &[]);
    let mut bus = host.ctx.bus.subscribe();
    let sid = create(&host).await;
    // Told once the session's setup is answered: no message is needed.
    let s = until(&host, &sid, "commands", |s| s.state == SessionState::Idle && !s.commands.is_empty()).await;
    // In the agent's order; the name with a space and the repeat are left out.
    let names: Vec<&str> = s.commands.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["compact", "project:release", "skills:seo-audit"]);
    assert_eq!(s.commands[0].hint.as_deref(), Some("[instructions]"));
    assert_eq!(s.commands[1].description, "Cut a release", "the first line only");
    assert_eq!(s.commands[1].hint, None);
    // session.list, which a client starts from, has them, and so did a change it was told of.
    let listed = host.ctx.store.session_list(None).unwrap();
    assert_eq!(listed.iter().find(|x| x.session_id == sid).unwrap().commands, s.commands);
    let mut told = false;
    while let Ok(m) = bus.try_recv() {
        if let BusMsg::SessionChanged(x) = m {
            told |= x.session_id == sid && x.commands == s.commands;
        }
    }
    assert!(told, "clients hear of the commands without asking");

    // Sent as a message, a command is the agent's to act on.
    host.sessions
        .prompt(SessionPromptParams { session_id: sid.clone(), prompt_id: "p1".into(), text: "/compact now".into(), attachments: vec![] }, "test")
        .unwrap();
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let ev = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
        if ev.iter().any(|e| e.kind == EventType::TurnEnd) {
            assert!(ev.iter().any(|e| e.kind == EventType::AgentMessage && e.payload["text"] == "echo: /compact now"), "{ev:#?}");
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "waiting for the turn: {ev:#?}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    until(&host, &sid, "idle after the turn", |s| s.state == SessionState::Idle).await;

    // Started again, the agent tells them again.
    host.sessions.end(&sid).await.unwrap();
    until(&host, &sid, "the end", |s| s.state == SessionState::Ended).await;
    host.sessions.resume(&sid).await.unwrap();
    let again = until(&host, &sid, "commands again", |s| s.state == SessionState::Idle && !s.commands.is_empty()).await;
    assert_eq!(again.commands, s.commands);
}

#[tokio::test]
async fn an_agent_that_tells_of_no_commands_offers_none() {
    let dir = tempdir();
    let host = open(dir.path(), &[("FAKE_AGENT_COMMANDS", "[]")]);
    let sid = create(&host).await;
    until(&host, &sid, "idle", |s| s.state == SessionState::Idle).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(host.ctx.store.session_get(&sid).unwrap().unwrap().commands.is_empty());
}

#[test]
fn commands_no_client_could_offer_are_left_out() {
    use agenthost_host::session::parse_commands;
    use serde_json::json;
    assert!(parse_commands(&json!(null)).is_empty());
    let long = "x".repeat(400);
    let got = parse_commands(&json!([
        {"name": "/review", "description": format!("  \n{long}\nmore"), "input": {"hint": ""}},
        {"name": "", "description": "nameless"},
        {"name": "a\tb"},
        {"name": "x".repeat(101)},
        {"description": "no name at all"},
        {"name": "plain"}
    ]));
    assert_eq!(got.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["review", "plain"]);
    assert_eq!(got[0].description.chars().count(), 300);
    assert!(got[0].description.ends_with('…'));
    assert_eq!(got[0].hint, None, "an empty hint is none");
    assert_eq!(got[1].description, "");
    let many: Vec<_> = (0..600).map(|i| json!({"name": format!("c{i}")})).collect();
    assert_eq!(parse_commands(&json!(many)).len(), 500);
}
