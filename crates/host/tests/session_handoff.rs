//! Handing a session to another agent (`session.handoff`), driven
//! in-process with the fake agent's two logins: the session keeps its
//! worktree and log, the new agent starts a conversation of its own and is
//! briefed on the old one with its first message, and edits and forks know
//! where the handoff was.

mod common;

use agenthost_host::Host;
use agenthost_proto::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(20);

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A host with a git workspace and a second login of the fake agent ("Work").
fn open(root: &Path) -> (Arc<Host>, String, AgentProfile, tempfile::TempDir) {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("README.md"), "initial\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "initial"]);

    let cfg = common::test_config(root);
    let host = Host::open(cfg).unwrap();
    let ws = Workspace {
        workspace_id: "ws_test".into(),
        name: "work".into(),
        path: work.display().to_string(),
        kind: WorkspaceKind::Folder,
        network: NetworkProfile::default(),
        connectors: vec![],
        skills: Default::default(),
        memory: Default::default(),
        created_at: 0,
        default_agent: None,
        default_profile_id: None,
    };
    host.ctx.store.workspace_insert(&ws).unwrap();
    // Outside the host's own data, as a login's folder has to be.
    let logins = tempdir();
    let login = logins.path().join("fake-work");
    std::fs::create_dir_all(&login).unwrap();
    let profile = agenthost_host::profiles::add(
        &host,
        AgentProfileAddParams {
            agent: AgentKind::Fake,
            name: "Work".into(),
            config_dir: login.display().to_string(),
        },
    )
    .unwrap();
    (host, ws.workspace_id, profile, logins)
}

async fn wait_state(host: &Host, sid: &str, state: SessionState) -> Session {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let s = host.ctx.store.session_get(sid).unwrap().unwrap();
        if s.state == state {
            return s;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "session is {} ({:?}), wanted {state}",
            s.state,
            s.state_reason
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_turn_after(host: &Host, sid: &str, after_seq: i64) -> Vec<Event> {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let evs = host.ctx.store.events_after(sid, after_seq, 1000).unwrap();
        let s = host.ctx.store.session_get(sid).unwrap().unwrap();
        if evs.iter().any(|e| e.kind == EventType::TurnEnd) && s.state == SessionState::Idle {
            return evs;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "turn did not finish (state={}, reason={:?})",
            s.state,
            s.state_reason
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn prompt(host: &Host, sid: &str, text: &str) -> i64 {
    host.sessions
        .prompt(
            SessionPromptParams {
                session_id: sid.into(),
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: text.into(),
                attachments: vec![],
            },
            "local",
        )
        .unwrap()
        .seq
}

async fn send_and_wait(host: &Host, sid: &str, text: &str) -> (i64, Vec<Event>) {
    let before = host.ctx.store.session_get(sid).unwrap().unwrap().last_seq;
    let seq = prompt(host, sid, text);
    (seq, wait_turn_after(host, sid, before).await)
}

fn reply(events: &[Event]) -> String {
    events
        .iter()
        .filter(|e| e.kind == EventType::AgentMessage)
        .filter_map(|e| e.payload["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn new_session(host: &Arc<Host>, ws_id: &str) -> Session {
    let s = host
        .sessions
        .create(
            SessionCreateParams {
                workspace_id: ws_id.into(),
                agent: AgentKind::Fake,
                profile_id: None,
                title: None,
                note_id: None,
            },
            Some("local"),
        )
        .await
        .unwrap();
    wait_state(host, &s.session_id, SessionState::Idle).await
}

fn to_work(sid: &str, profile: &AgentProfile) -> SessionHandoffParams {
    SessionHandoffParams {
        session_id: sid.into(),
        agent: AgentKind::Fake,
        profile_id: Some(profile.profile_id.clone()),
    }
}

fn to_default(sid: &str) -> SessionHandoffParams {
    SessionHandoffParams { session_id: sid.into(), agent: AgentKind::Fake, profile_id: None }
}

#[tokio::test]
async fn handoff_keeps_the_session_and_briefs_the_new_agent_once() {
    let t = tempdir();
    let (host, ws_id, work, _logins) = open(t.path());
    let s = new_session(&host, &ws_id).await;
    let sid = s.session_id.clone();
    let wt = s.worktree.clone().unwrap();
    let first_acp = s.acp_session_id.clone().unwrap();

    send_and_wait(&host, &sid, "add a dark theme").await;
    std::fs::write(PathBuf::from(&wt.path).join("README.md"), "changed by the first agent\n").unwrap();

    let handed = host.sessions.handoff(to_work(&sid, &work), "phone").await.unwrap();
    assert_eq!(handed.state, SessionState::Starting);
    assert_eq!(handed.profile_id.as_deref(), Some(work.profile_id.as_str()));
    let s = wait_state(&host, &sid, SessionState::Idle).await;

    // The same session, in the same place, with a conversation of the new agent's.
    assert_eq!(s.session_id, sid);
    assert_eq!(s.agent, AgentKind::Fake);
    assert_eq!(s.profile_id.as_deref(), Some(work.profile_id.as_str()));
    assert_eq!(s.worktree.as_ref(), Some(&wt));
    assert_ne!(s.acp_session_id.as_deref(), Some(first_acp.as_str()));
    assert!(s.acp_session_id.is_some());
    assert!(!s.config_options.is_empty(), "the new agent's settings are the session's");

    // The log says who took over from whom, and at whose word.
    let all = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
    let changed: Vec<&Event> = all.iter().filter(|e| e.kind == EventType::AgentChanged).collect();
    assert_eq!(changed.len(), 1);
    let p = &changed[0].payload;
    assert_eq!(p["from"]["agent"], "fake");
    assert_eq!(p["from"]["name"], "Fake agent");
    assert_eq!(p["to"]["profile_id"], work.profile_id.as_str());
    assert_eq!(p["to"]["name"], "Fake agent · Work");
    assert_eq!(p["device"], "phone");
    assert_eq!(host.ctx.store.session_brief_seq(&sid).unwrap(), Some(changed[0].seq));

    // Its first message arrives behind the brief: the fake agent echoes all it got.
    let (seq, evs) = send_and_wait(&host, &sid, "carry on").await;
    let r = reply(&evs);
    assert!(r.starts_with("echo: <session-handoff>"), "{r}");
    assert!(r.contains("a session that Fake agent worked on before you"), "{r}");
    assert!(r.contains("1. add a dark theme"), "{r}");
    assert!(r.contains("echo: add a dark theme"), "{r}");
    assert!(r.contains(" M README.md"), "{r}");
    assert!(r.trim_end().ends_with("</session-handoff>\ncarry on"), "{r}");
    let started = evs
        .iter()
        .find(|e| e.kind == EventType::SessionState && e.payload["prompt_seq"] == seq)
        .expect("the turn began");
    assert_eq!(started.payload["handoff_brief"], true);
    // What the user wrote is what the log shows.
    let shown = all_prompts(&host, &sid);
    assert_eq!(shown, vec!["add a dark theme", "carry on"]);

    // The whole earlier conversation is where the brief says.
    let file = r
        .split_whitespace()
        .find(|w| w.ends_with(agenthost_host::handoff::TRANSCRIPT_FILE))
        .expect("the brief names the transcript");
    let transcript = std::fs::read_to_string(file).unwrap();
    assert!(transcript.contains("## User\n\nadd a dark theme"), "{transcript}");
    assert!(transcript.contains("## Agent\n\necho: add a dark theme"), "{transcript}");

    // Once: the agent has it now.
    assert_eq!(host.ctx.store.session_brief_seq(&sid).unwrap(), None);
    let (_, evs) = send_and_wait(&host, &sid, "and then").await;
    assert_eq!(reply(&evs), "echo: and then");

    // And back again: the brief tells of both agents' turns.
    host.sessions.handoff(to_default(&sid), "local").await.unwrap();
    wait_state(&host, &sid, SessionState::Idle).await;
    let (_, evs) = send_and_wait(&host, &sid, "third agent").await;
    let r = reply(&evs);
    assert!(r.contains("Fake agent, then Fake agent · Work worked on before you"), "{r}");
    assert!(r.contains("3. and then"), "{r}");

    host.sessions.end(&sid).await.unwrap();
}

fn all_prompts(host: &Host, sid: &str) -> Vec<String> {
    let all = host.ctx.store.events_after(sid, 0, 1000).unwrap();
    active_events(&all)
        .into_iter()
        .filter(|e| e.kind == EventType::Prompt)
        .filter_map(|e| e.payload["text"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn handoff_is_refused_when_it_cannot_be_clean() {
    let t = tempdir();
    let (host, ws_id, work, _logins) = open(t.path());
    let s = new_session(&host, &ws_id).await;
    let sid = s.session_id.clone();

    // To the login it has.
    let e = host.sessions.handoff(to_default(&sid), "local").await.unwrap_err();
    assert!(e.message.contains("already runs with Fake agent"), "{}", e.message);

    // To a login that is not there, or of another agent.
    let mut p = to_default(&sid);
    p.profile_id = Some("prof_missing".into());
    assert!(host.sessions.handoff(p, "local").await.is_err());
    let mut p = to_work(&sid, &work);
    p.agent = AgentKind::Claude;
    let e = host.sessions.handoff(p, "local").await.unwrap_err();
    assert!(e.message.contains("is not a Claude Code profile"), "{}", e.message);

    // While a turn runs.
    prompt(&host, &sid, "sleep 30");
    wait_state(&host, &sid, SessionState::Running).await;
    let e = host.sessions.handoff(to_work(&sid, &work), "local").await.unwrap_err();
    assert!(e.message.contains("stop the current turn"), "{}", e.message);
    host.sessions.cancel(&sid).unwrap();
    let s = wait_state(&host, &sid, SessionState::Idle).await;
    assert_eq!(s.profile_id, None, "a refused handoff changes nothing");
    let all = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
    assert!(!all.iter().any(|e| e.kind == EventType::AgentChanged));

    // Stopped, it can be handed over; the brief says the turn was cut short.
    host.sessions.handoff(to_work(&sid, &work), "local").await.unwrap();
    wait_state(&host, &sid, SessionState::Idle).await;
    // Not forked before the new agent has a conversation worth forking.
    let e = host
        .sessions
        .fork(
            SessionForkParams { session_id: sid.clone(), title: None, cursor_id: None, files: Default::default() },
            Some("local"),
        )
        .await
        .unwrap_err();
    assert!(e.message.contains("has not answered in this session yet"), "{}", e.message);
    let (_, evs) = send_and_wait(&host, &sid, "what now").await;
    let r = reply(&evs);
    assert!(r.contains("## Unfinished\nThe user stopped the last turn before it finished."), "{r}");

    host.sessions.end(&sid).await.unwrap();
}

#[tokio::test]
async fn an_ended_session_is_started_again_by_a_handoff() {
    let t = tempdir();
    let (host, ws_id, work, _logins) = open(t.path());
    let s = new_session(&host, &ws_id).await;
    let sid = s.session_id.clone();
    send_and_wait(&host, &sid, "first task").await;
    host.sessions.end(&sid).await.unwrap();
    wait_state(&host, &sid, SessionState::Ended).await;
    // Its actor has gone when its handle has.
    let deadline = tokio::time::Instant::now() + T;
    while host.sessions.handle(&sid).is_some() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    host.sessions.handoff(to_work(&sid, &work), "local").await.unwrap();
    let s = wait_state(&host, &sid, SessionState::Idle).await;
    assert_eq!(s.profile_id.as_deref(), Some(work.profile_id.as_str()));
    let (_, evs) = send_and_wait(&host, &sid, "pick it up").await;
    let r = reply(&evs);
    assert!(r.contains("1. first task") && r.trim_end().ends_with("pick it up"), "{r}");
    host.sessions.end(&sid).await.unwrap();
}

async fn edit(host: &Arc<Host>, sid: &str, prompt_seq: i64, text: &str) -> Vec<Event> {
    let r = host
        .sessions
        .edit_prompt(
            SessionEditPromptParams {
                session_id: sid.into(),
                prompt_seq,
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: text.into(),
                attachments: vec![],
                restore_files: false,
            },
            "local",
        )
        .await
        .unwrap();
    assert!(r.accepted);
    wait_turn_after(host, sid, r.seq - 1).await
}

#[tokio::test]
async fn editing_across_a_handoff_starts_afresh_with_a_brief_of_what_came_before() {
    let t = tempdir();
    let (host, ws_id, work, _logins) = open(t.path());
    let s = new_session(&host, &ws_id).await;
    let sid = s.session_id.clone();

    send_and_wait(&host, &sid, "first task").await;
    let (p2, _) = send_and_wait(&host, &sid, "second task").await;
    host.sessions.handoff(to_work(&sid, &work), "local").await.unwrap();
    wait_state(&host, &sid, SessionState::Idle).await;
    let (p3, _) = send_and_wait(&host, &sid, "third task").await;
    let (p4, _) = send_and_wait(&host, &sid, "fourth task").await;

    // A message the new agent answered after one of its own: rewound in its
    // own conversation, as ever, with no brief.
    let evs = edit(&host, &sid, p4, "fourth, corrected").await;
    assert_eq!(reply(&evs), "echo: fourth, corrected");

    // The first message after the handoff: what precedes it was the old
    // agent's, so the new one starts again and is told of it.
    let evs = edit(&host, &sid, p3, "third, corrected").await;
    let r = reply(&evs);
    assert!(r.starts_with("echo: <session-handoff>"), "{r}");
    assert!(r.contains("1. first task") && r.contains("2. second task"), "{r}");
    assert!(!r.contains("third task") && !r.contains("fourth"), "{r}");
    assert!(r.trim_end().ends_with("third, corrected"), "{r}");
    assert_eq!(host.ctx.store.session_brief_seq(&sid).unwrap(), None);

    // A message from before the handoff: the new agent answers it, knowing
    // only what came before that message.
    let evs = edit(&host, &sid, p2, "second, corrected").await;
    let r = reply(&evs);
    assert!(r.starts_with("echo: <session-handoff>"), "{r}");
    assert!(r.contains("1. first task"), "{r}");
    assert!(!r.contains("second task") && !r.contains("third"), "{r}");
    assert!(r.contains("another agent worked on before you"), "{r}");
    assert_eq!(all_prompts(&host, &sid), vec!["first task", "second, corrected"]);

    // The rewind hid the handoff; the log still says whose answers follow.
    let all = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
    let active = active_events(&all);
    let seams: Vec<&&Event> = active.iter().filter(|e| e.kind == EventType::AgentChanged).collect();
    assert_eq!(seams.len(), 1);
    assert_eq!(seams[0].payload["to"]["name"], "Fake agent · Work");
    let answer = active.iter().rev().find(|e| e.kind == EventType::AgentMessage).unwrap();
    assert!(seams[0].seq < answer.seq);
    let s = host.ctx.store.session_get(&sid).unwrap().unwrap();
    assert_eq!(s.profile_id.as_deref(), Some(work.profile_id.as_str()));
    assert!(s.title.is_some(), "the session keeps its name");

    // And the conversation goes on from there without another brief.
    let (_, evs) = send_and_wait(&host, &sid, "onwards").await;
    assert_eq!(reply(&evs), "echo: onwards");

    host.sessions.end(&sid).await.unwrap();
}
