//! In-place prompt editing driven in-process: Turn 1 reset (`session/new`),
//! Turn 2+ cursor rewind (`session/fork` with `cursorId`), file checkpoint
//! diffing and in-place restore/keep, mid-turn cancel + edit, consecutive
//! edits, and refusals.

mod common;

use agenthost_host::Host;
use agenthost_proto::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(20);

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP")
        .unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn open(root: &Path) -> (Arc<Host>, String, PathBuf) {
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
    (host, ws.workspace_id, work)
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

async fn send_and_wait(host: &Host, sid: &str, text: &str) -> (i64, Vec<Event>) {
    let before = host.ctx.store.session_get(sid).unwrap().unwrap().last_seq;
    let res = host
        .sessions
        .prompt(
            SessionPromptParams {
                session_id: sid.into(),
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: text.into(),
                attachments: vec![],
            },
            "local",
        )
        .unwrap();
    let evs = wait_turn_after(host, sid, before).await;
    (res.seq, evs)
}

#[tokio::test]
async fn edit_turn_one_and_turn_two_rewinds_context_and_restores_or_keeps_files() {
    let t = tempdir();
    let (host, ws_id, _work) = open(t.path());

    let s = host
        .sessions
        .create(
            SessionCreateParams {
                workspace_id: ws_id,
                agent: AgentKind::Fake,
                profile_id: None,
                title: None,
                note_id: None,
            },
            Some("local"),
        )
        .await
        .unwrap();
    let sid = s.session_id.clone();
    let s = wait_state(&host, &sid, SessionState::Idle).await;
    let wt_dir = PathBuf::from(s.worktree.as_ref().unwrap().path.clone());
    let first_acp_id = s.acp_session_id.clone().unwrap();

    // Turn 1: send mistaken prompt and mutate a file during/after it.
    let (p1_seq, _) = send_and_wait(&host, &sid, "mistyped first prompt").await;

    // Preview before any file change -> files_changed is false.
    let prev_clean = host
        .sessions
        .edit_preview(SessionEditPreviewParams {
            session_id: sid.clone(),
            prompt_seq: p1_seq,
        })
        .await
        .unwrap();
    assert!(prev_clean.can_edit);
    assert!(prev_clean.has_checkpoint);
    assert!(!prev_clean.files_changed);
    assert_eq!(prev_clean.changed_files, 0);

    // Mutate worktree files (simulating edits made during Turn 1).
    std::fs::write(wt_dir.join("README.md"), "modified-in-turn-1\n").unwrap();
    std::fs::write(wt_dir.join("stray.txt"), "untracked-by-turn-1\n").unwrap();

    let prev_dirty = host
        .sessions
        .edit_preview(SessionEditPreviewParams {
            session_id: sid.clone(),
            prompt_seq: p1_seq,
        })
        .await
        .unwrap();
    assert!(prev_dirty.can_edit);
    assert!(prev_dirty.has_checkpoint);
    assert!(prev_dirty.files_changed);
    assert_eq!(prev_dirty.changed_files, 2);

    // Edit Turn 1 with restore_files = true: resets ACP via session/new, reverts files, re-sends!
    let edit1 = host
        .sessions
        .edit_prompt(
            SessionEditPromptParams {
                session_id: sid.clone(),
                prompt_seq: p1_seq,
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: "corrected first prompt".into(),
                attachments: vec![],
                restore_files: true,
            },
            "local",
        )
        .await
        .unwrap();
    assert!(edit1.accepted);
    wait_turn_after(&host, &sid, edit1.seq).await;

    let s_after1 = host.ctx.store.session_get(&sid).unwrap().unwrap();
    assert_ne!(s_after1.acp_session_id.as_deref(), Some(first_acp_id.as_str()));
    assert_eq!(
        std::fs::read_to_string(wt_dir.join("README.md")).unwrap(),
        "initial\n"
    );
    assert!(!wt_dir.join("stray.txt").exists());

    // Active transcript only contains the corrected first prompt and its reply.
    let all_ev = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
    let active_prompts: Vec<&str> = active_events(&all_ev)
        .into_iter()
        .filter(|e| e.kind == EventType::Prompt)
        .filter_map(|e| e.payload["text"].as_str())
        .collect();
    assert_eq!(active_prompts, vec!["corrected first prompt"]);

    // Turn 2: make a file change before Turn 2, then send Turn 2, then mutate again.
    std::fs::write(wt_dir.join("README.md"), "after-turn-1\n").unwrap();
    let (p2_seq, _) = send_and_wait(&host, &sid, "mistyped second prompt").await;
    std::fs::write(wt_dir.join("README.md"), "modified-in-turn-2\n").unwrap();

    let prev2 = host
        .sessions
        .edit_preview(SessionEditPreviewParams {
            session_id: sid.clone(),
            prompt_seq: p2_seq,
        })
        .await
        .unwrap();
    assert!(prev2.can_edit);
    assert!(prev2.has_checkpoint);
    assert!(prev2.files_changed);
    assert_eq!(prev2.changed_files, 1);

    // Edit Turn 2 with restore_files = false (keep current files!).
    let edit2 = host
        .sessions
        .edit_prompt(
            SessionEditPromptParams {
                session_id: sid.clone(),
                prompt_seq: p2_seq,
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: "second prompt attempt 2".into(),
                attachments: vec![],
                restore_files: false,
            },
            "local",
        )
        .await
        .unwrap();
    assert!(edit2.accepted);
    wait_turn_after(&host, &sid, edit2.seq).await;
    assert_eq!(
        std::fs::read_to_string(wt_dir.join("README.md")).unwrap(),
        "modified-in-turn-2\n"
    );

    // Edit Turn 2 a second time, this time restoring files back to before Turn 2!
    let edit2b = host
        .sessions
        .edit_prompt(
            SessionEditPromptParams {
                session_id: sid.clone(),
                prompt_seq: edit2.seq,
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: "second prompt final".into(),
                attachments: vec![],
                restore_files: true,
            },
            "local",
        )
        .await
        .unwrap();
    assert!(edit2b.accepted);
    wait_turn_after(&host, &sid, edit2b.seq).await;
    assert_eq!(
        std::fs::read_to_string(wt_dir.join("README.md")).unwrap(),
        "modified-in-turn-2\n" // Turn 2 attempt 2's pre-turn checkpoint had modified-in-turn-2
    );

    let all_ev = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
    let active_prompts: Vec<&str> = active_events(&all_ev)
        .into_iter()
        .filter(|e| e.kind == EventType::Prompt)
        .filter_map(|e| e.payload["text"].as_str())
        .collect();
    assert_eq!(
        active_prompts,
        vec!["corrected first prompt", "second prompt final"]
    );
    let active_replies: Vec<&str> = active_events(&all_ev)
        .into_iter()
        .filter(|e| e.kind == EventType::AgentMessage)
        .filter_map(|e| e.payload["text"].as_str())
        .collect();
    assert_eq!(
        active_replies,
        vec!["echo: corrected first prompt", "echo: second prompt final"]
    );

    host.sessions.end(&sid).await.unwrap();
}

#[tokio::test]
async fn edit_prompt_cancels_running_turn_before_rewinding() {
    let t = tempdir();
    let (host, ws_id, _work) = open(t.path());

    let s = host
        .sessions
        .create(
            SessionCreateParams {
                workspace_id: ws_id,
                agent: AgentKind::Fake,
                profile_id: None,
                title: None,
                note_id: None,
            },
            Some("local"),
        )
        .await
        .unwrap();
    let sid = s.session_id.clone();
    wait_state(&host, &sid, SessionState::Idle).await;

    // Start a slow turn (stays running until cancelled).
    let slow = host
        .sessions
        .prompt(
            SessionPromptParams {
                session_id: sid.clone(),
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: "sleep 10".into(),
                attachments: vec![],
            },
            "local",
        )
        .unwrap();
    wait_state(&host, &sid, SessionState::Running).await;

    // Edit the in-flight prompt directly without calling cancel first!
    let edited = host
        .sessions
        .edit_prompt(
            SessionEditPromptParams {
                session_id: sid.clone(),
                prompt_seq: slow.seq,
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: "fast replacement".into(),
                attachments: vec![],
                restore_files: false,
            },
            "local",
        )
        .await
        .unwrap();
    assert!(edited.accepted);
    wait_turn_after(&host, &sid, edited.seq).await;

    let all_ev = host.ctx.store.events_after(&sid, 0, 1000).unwrap();
    let active_prompts: Vec<&str> = active_events(&all_ev)
        .into_iter()
        .filter(|e| e.kind == EventType::Prompt)
        .filter_map(|e| e.payload["text"].as_str())
        .collect();
    assert_eq!(active_prompts, vec!["fast replacement"]);

    let active_replies: Vec<&str> = active_events(&all_ev)
        .into_iter()
        .filter(|e| e.kind == EventType::AgentMessage)
        .filter_map(|e| e.payload["text"].as_str())
        .collect();
    assert_eq!(active_replies, vec!["echo: fast replacement"]);

    host.sessions.end(&sid).await.unwrap();
}
