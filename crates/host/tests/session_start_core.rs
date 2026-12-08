//! A new session, driven in process without the host's socket: it is there
//! at once, and its worktree is checked out as it starts, from the remote's
//! main branch.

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
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, message: &str) -> String {
    std::fs::write(dir.join(file), message).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A host that isn't serving, with one workspace: your clone (`work`) of an
/// `origin` that has a commit you haven't pulled. Returns the workspace's
/// id and folder, and that commit.
fn open(root: &Path) -> (Arc<Host>, String, PathBuf, String) {
    let (origin, work, theirs) = (root.join("origin.git"), root.join("work"), root.join("theirs"));
    std::fs::create_dir(&theirs).unwrap();
    git(&theirs, &["init", "-q", "-b", "main"]);
    commit(&theirs, "README.md", "one");
    git(root, &["clone", "-q", "--bare", theirs.to_str().unwrap(), origin.to_str().unwrap()]);
    git(&theirs, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(root, &["clone", "-q", origin.to_str().unwrap(), work.to_str().unwrap()]);
    let two = commit(&theirs, "new.txt", "two");
    git(&theirs, &["push", "-q", "origin", "main"]);

    let host = Host::open(common::test_config(root)).unwrap();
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
    (host, ws.workspace_id, work, two)
}

fn new_session(ws: &str) -> SessionCreateParams {
    SessionCreateParams { workspace_id: ws.into(), agent: AgentKind::Fake, profile_id: None, title: None, note_id: None }
}

/// Wait until the session is `state`, or panic with where it got to.
async fn wait_state(host: &Host, sid: &str, state: SessionState) -> Session {
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let s = host.ctx.store.session_get(sid).unwrap().unwrap();
        if s.state == state {
            return s;
        }
        assert!(tokio::time::Instant::now() < deadline, "session is {} ({:?}), wanted {state}", s.state, s.state_reason);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Creating a session doesn't wait for its checkout (seconds, in a large
/// repository): the session comes back with its worktree and branch named,
/// and the worktree is made as it starts, from what the remote has now.
#[tokio::test]
async fn a_session_is_there_at_once_and_its_worktree_comes_as_it_starts() {
    let dir = tempdir();
    let (host, ws, work, two) = open(dir.path());
    let s = host.sessions.create(new_session(&ws), Some("test")).await.unwrap();
    let wt = s.worktree.clone().expect("named when the session is created");
    assert_eq!(s.state, SessionState::Created);
    assert!(wt.branch.starts_with("agenthost/"), "{}", wt.branch);
    // Nothing of the session has run yet (one thread, and no await since).
    assert!(!Path::new(&wt.path).exists(), "the checkout ran before the session was returned");
    assert_eq!(git(&work, &["branch", "--list", &wt.branch]), "");

    let idle = wait_state(&host, &s.session_id, SessionState::Idle).await;
    assert_eq!(idle.worktree, Some(wt.clone()));
    // From the remote's main branch as it is now, not your `main`.
    assert_eq!(git(Path::new(&wt.path), &["rev-parse", "HEAD"]), two);
    assert_eq!(git(Path::new(&wt.path), &["rev-parse", "--abbrev-ref", "HEAD"]), wt.branch);
    assert_ne!(git(&work, &["rev-parse", "main"]), two);
    // Nothing changed yet, measured against that same branch.
    let c = agenthost_host::files::changes(&host.ctx, &s.session_id).await.unwrap();
    assert_eq!((c.patch.as_str(), c.against.as_deref(), c.base.as_str()), ("", Some("origin/main"), two.as_str()));
    host.sessions.end(&s.session_id).await.unwrap();
}

/// A worktree git refuses to make no longer fails `session.create`: the
/// session is there, and its start fails with git's reason.
#[tokio::test]
async fn a_worktree_that_cannot_be_made_fails_the_start_with_the_reason() {
    let dir = tempdir();
    let (host, ws, work, _) = open(dir.path());
    // Where git keeps its worktrees is a file: no worktree can be added.
    std::fs::write(work.join(".git/worktrees"), "").unwrap();
    let s = host.sessions.create(new_session(&ws), Some("test")).await.unwrap();
    let failed = wait_state(&host, &s.session_id, SessionState::Failed).await;
    let reason = failed.state_reason.unwrap_or_default();
    assert!(reason.contains("could not create a worktree") && reason.contains("git worktree list"), "{reason}");
    assert!(!Path::new(&s.worktree.unwrap().path).exists());
}

/// While a session's worktree is still being checked out, what the Changes
/// and Files views ask for is answered from what it starts from, not with
/// "its folder and branch are gone".
#[tokio::test]
async fn changes_and_files_of_a_session_that_is_still_starting() {
    let dir = tempdir();
    let (host, ws, work, _) = open(dir.path());
    // A session as `session.create` leaves it, with nothing started.
    let wt = SessionWorktree { path: dir.path().join("not-yet").display().to_string(), branch: "agenthost/notyet".into() };
    let s = Session {
        session_id: "ses_notyet".into(),
        workspace_id: ws,
        agent: AgentKind::Fake,
        profile_id: None,
        archived_at: None,
        worktree: Some(wt.clone()),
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
        state: SessionState::Created,
        state_reason: None,
        acp_session_id: None,
        title: None,
        created_at: 1,
        updated_at: 1,
        last_seq: 0,
    };
    host.ctx.store.session_insert(&s).unwrap();
    host.ctx.store.session_set_worktree(&s.session_id, &wt, "").unwrap();
    let one = git(&work, &["rev-parse", "refs/remotes/origin/main"]);

    let c = agenthost_host::files::changes(&host.ctx, &s.session_id).await.unwrap();
    assert_eq!((c.branch.as_str(), c.patch.as_str(), c.against.as_deref(), c.base.as_str()), ("agenthost/notyet", "", Some("origin/main"), one.as_str()));
    let f = agenthost_host::files::list(&host.ctx, &s.session_id).await.unwrap();
    assert_eq!(f.files, vec!["README.md"]);
    let r = agenthost_host::files::read(&host.ctx, SessionFileReadParams { session_id: s.session_id.clone(), path: "README.md".into() }).await.unwrap();
    assert_eq!(r.text.as_deref(), Some("one"));
}

/// Archiving a session whose agent is still saying what was worth keeping
/// (workspace memory) returns at once, and its worktree goes once the agent
/// has, unless it was unarchived meanwhile.
#[tokio::test]
async fn an_archived_sessions_worktree_goes_after_its_memory_review() {
    let dir = tempdir();
    let (host, ws, _, _) = open(dir.path());
    let send = |sid: &str, id: &str, text: &str| {
        host.sessions
            .prompt(SessionPromptParams { session_id: sid.into(), prompt_id: id.into(), text: text.into(), attachments: vec![] }, "test")
            .unwrap();
    };
    let turns = |sid: &str| {
        host.ctx.store.events_after(sid, 0, 10_000).unwrap().iter().filter(|e| e.kind == EventType::TurnEnd).count()
    };
    let s = host.sessions.create(new_session(&ws), Some("test")).await.unwrap();
    let wt = s.worktree.clone().unwrap();
    wait_state(&host, &s.session_id, SessionState::Idle).await;
    for (i, text) in ["one", "two"].iter().enumerate() {
        send(&s.session_id, &format!("p{i}"), text);
        let deadline = tokio::time::Instant::now() + T;
        while turns(&s.session_id) <= i {
            assert!(tokio::time::Instant::now() < deadline, "turn {i}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    host.sessions.set_archived(&s.session_id, true).await.unwrap();
    let deadline = tokio::time::Instant::now() + T;
    while Path::new(&wt.path).exists() {
        assert!(tokio::time::Instant::now() < deadline, "the worktree is still there");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(host.sessions.handle(&s.session_id).is_none());
}

fn events(host: &Host, sid: &str) -> Vec<Event> {
    host.ctx.store.events_after(sid, 0, 10_000).unwrap()
}

/// Send a message and wait for the turn it starts to end.
async fn turn(host: &Host, sid: &str, id: &str, text: &str) {
    let ended = |host: &Host| events(host, sid).iter().filter(|e| e.kind == EventType::TurnEnd).count();
    let before = ended(host);
    host.sessions
        .prompt(SessionPromptParams { session_id: sid.into(), prompt_id: id.into(), text: text.into(), attachments: vec![] }, "test")
        .unwrap();
    let deadline = tokio::time::Instant::now() + T;
    while ended(host) == before {
        assert!(tokio::time::Instant::now() < deadline, "the turn never ended");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    wait_state(host, sid, SessionState::Idle).await;
}

/// An archived session can be started again (`session.resume`): it leaves the
/// archive, its worktree comes back from its branch, its agent loads the same
/// conversation without the log saying it all twice, and it takes messages.
#[tokio::test]
async fn an_archived_session_is_resumed_with_its_conversation() {
    let dir = tempdir();
    let (host, ws, _work, _) = open(dir.path());
    let s = host.sessions.create(new_session(&ws), Some("test")).await.unwrap();
    let sid = s.session_id.as_str();
    let idle = wait_state(&host, sid, SessionState::Idle).await;
    let (wt, acp) = (idle.worktree.clone().unwrap(), idle.acp_session_id.clone().expect("the agent's session"));
    turn(&host, sid, "p1", "hello").await;

    // Live already: returned as it is.
    assert_eq!(host.sessions.resume(sid).await.unwrap().state, SessionState::Idle);

    let archived = host.sessions.set_archived(sid, true).await.unwrap();
    assert_eq!(archived.state, SessionState::Ended);
    assert!(archived.archived_at.is_some());
    let deadline = tokio::time::Instant::now() + T;
    while host.sessions.handle(sid).is_some() || Path::new(&wt.path).exists() {
        assert!(tokio::time::Instant::now() < deadline, "the archived session's agent or worktree never went");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // Ended sessions take no messages.
    assert!(host.sessions.prompt(SessionPromptParams { session_id: sid.into(), prompt_id: "p-no".into(), text: "anyone?".into(), attachments: vec![] }, "test").is_err());
    let said = |host: &Host| events(host, sid).iter().filter(|e| matches!(e.kind, EventType::Prompt | EventType::AgentMessage)).count();
    let before = said(&host);

    let resumed = host.sessions.resume(sid).await.unwrap();
    assert_eq!((resumed.state, resumed.state_reason.as_deref(), resumed.archived_at), (SessionState::Starting, Some("resuming"), None));
    let idle = wait_state(&host, sid, SessionState::Idle).await;
    assert_eq!(idle.acp_session_id.as_deref(), Some(acp.as_str()), "the same conversation");
    assert_eq!(idle.worktree, Some(wt.clone()));
    assert_eq!(git(Path::new(&wt.path), &["rev-parse", "--abbrev-ref", "HEAD"]), wt.branch);
    assert_eq!(said(&host), before, "what the agent replayed as it loaded went into the log again");

    turn(&host, sid, "p2", "and again").await;
    assert!(said(&host) > before);
    host.sessions.end(sid).await.unwrap();
}

/// An ended session that was never archived resumes too; one whose agent
/// never started has no conversation to pick up, and says so.
#[tokio::test]
async fn resuming_needs_a_conversation_to_pick_up() {
    let dir = tempdir();
    let (host, ws, work, _) = open(dir.path());
    let s = host.sessions.create(new_session(&ws), Some("test")).await.unwrap();
    wait_state(&host, &s.session_id, SessionState::Idle).await;
    host.sessions.end(&s.session_id).await.unwrap();
    wait_state(&host, &s.session_id, SessionState::Ended).await;
    let deadline = tokio::time::Instant::now() + T;
    while host.sessions.handle(&s.session_id).is_some() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    host.sessions.resume(&s.session_id).await.unwrap();
    wait_state(&host, &s.session_id, SessionState::Idle).await;
    host.sessions.end(&s.session_id).await.unwrap();

    // Failed before its agent started (no worktree could be made).
    let _ = std::fs::remove_dir_all(work.join(".git/worktrees"));
    std::fs::write(work.join(".git/worktrees"), "").unwrap();
    let f = host.sessions.create(new_session(&ws), Some("test")).await.unwrap();
    wait_state(&host, &f.session_id, SessionState::Failed).await;
    let e = host.sessions.resume(&f.session_id).await.unwrap_err();
    assert!(e.message.contains("no conversation to resume"), "{}", e.message);
    assert!(host.sessions.resume("ses_missing").await.is_err());
}
