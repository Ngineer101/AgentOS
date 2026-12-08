//! Session forking driven in-process (no host socket needed): full fork,
//! dirty/clean worktree choice, earlier-message ACP cursor fork with git tree
//! checkpoint rewind, stats non-double-counting, archived fork, and refusals.

mod common;

use agenthost_host::Host;
use agenthost_proto::jsonrpc::codes;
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

fn open(root: &Path, mutate: impl FnOnce(&mut agenthost_host::HostConfig)) -> (Arc<Host>, String, PathBuf) {
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("README.md"), "initial\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "initial"]);

    let mut cfg = common::test_config(root);
    mutate(&mut cfg);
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

async fn send_and_wait(host: &Host, sid: &str, text: &str) -> Vec<Event> {
    let before = host.ctx.store.session_get(sid).unwrap().unwrap().last_seq;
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
        .unwrap();
    let deadline = tokio::time::Instant::now() + T;
    loop {
        let evs = host.ctx.store.events_after(sid, before, 1000).unwrap();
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

#[tokio::test]
async fn fork_copies_history_supports_dirty_clean_and_rewinds_files_at_cursor() {
    let dir = tempdir();
    let (host, ws, _) = open(dir.path(), |_| {});

    let parent = host
        .sessions
        .create(
            SessionCreateParams {
                workspace_id: ws.clone(),
                agent: AgentKind::Fake,
                profile_id: None,
                title: Some("Original Task".into()),
                note_id: None,
            },
            Some("local"),
        )
        .await
        .unwrap();
    let parent = wait_state(&host, &parent.session_id, SessionState::Idle).await;
    let parent_wt = parent.worktree.clone().expect("git workspace gets worktree");

    // Turn 1: write step1.txt (uncommitted).
    send_and_wait(&host, &parent.session_id, "write step1.txt first-version").await;
    assert_eq!(
        std::fs::read_to_string(Path::new(&parent_wt.path).join("step1.txt")).unwrap(),
        "first-version"
    );

    // Turn 2: write step2.txt (uncommitted). Fake agent emits `cursor_update`
    // before Turn 2, and host captures Turn 1's git tree checkpoint.
    let turn2_events =
        send_and_wait(&host, &parent.session_id, "write step2.txt second-version").await;

    let cursor_ev = turn2_events
        .iter()
        .find(|e| e.kind == EventType::SessionCursor)
        .expect("expected a session.cursor event before turn 2");
    let cursor_id = cursor_ev.payload["cursor_id"]
        .as_str()
        .expect("cursor_id")
        .to_string();
    assert_eq!(cursor_ev.payload["can_fork"], serde_json::json!(true));
    assert_eq!(cursor_ev.payload["has_checkpoint"], serde_json::json!(true));

    // Preview at end of session reports both untracked files.
    let preview_end = host
        .sessions
        .fork_preview(SessionForkPreviewParams {
            session_id: parent.session_id.clone(),
            cursor_id: None,
        })
        .await
        .unwrap();
    assert!(preview_end.has_worktree);
    assert_eq!(preview_end.untracked_files, 2);
    assert!(!preview_end.has_checkpoint);

    // Preview at cursor reports the git checkpoint is available.
    let preview_cur = host
        .sessions
        .fork_preview(SessionForkPreviewParams {
            session_id: parent.session_id.clone(),
            cursor_id: Some(cursor_id.clone()),
        })
        .await
        .unwrap();
    assert!(preview_cur.has_checkpoint);

    // 1) Fork from end with IncludeUncommitted: keeps both turns and both files.
    let fork_dirty = host
        .sessions
        .fork(
            SessionForkParams {
                session_id: parent.session_id.clone(),
                title: None,
                cursor_id: None,
                files: ForkFilesMode::IncludeUncommitted,
            },
            Some("local"),
        )
        .await
        .unwrap();
    let fork_dirty = wait_state(&host, &fork_dirty.session_id, SessionState::Idle).await;
    assert_eq!(fork_dirty.title.as_deref(), Some("Fork of Original Task"));
    let origin = fork_dirty.forked_from.as_ref().expect("forked_from");
    assert_eq!(origin.session_id, parent.session_id);
    assert_eq!(origin.branch.as_deref(), Some(parent_wt.branch.as_str()));
    let dirty_wt = fork_dirty.worktree.as_ref().expect("fork gets own worktree");
    assert_ne!(dirty_wt.branch, parent_wt.branch);
    assert_eq!(
        std::fs::read_to_string(Path::new(&dirty_wt.path).join("step1.txt")).unwrap(),
        "first-version"
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&dirty_wt.path).join("step2.txt")).unwrap(),
        "second-version"
    );

    // 2) Fork from end with LastCommit: starts clean without step1.txt or step2.txt.
    let fork_clean = host
        .sessions
        .fork(
            SessionForkParams {
                session_id: parent.session_id.clone(),
                title: None,
                cursor_id: None,
                files: ForkFilesMode::LastCommit,
            },
            Some("local"),
        )
        .await
        .unwrap();
    let fork_clean = wait_state(&host, &fork_clean.session_id, SessionState::Idle).await;
    let clean_wt = fork_clean.worktree.as_ref().unwrap();
    assert!(!Path::new(&clean_wt.path).join("step1.txt").exists());
    assert!(!Path::new(&clean_wt.path).join("step2.txt").exists());

    // 3) Fork at earlier cursor with Checkpoint: rewinds BOTH conversation AND files!
    let fork_cp = host
        .sessions
        .fork(
            SessionForkParams {
                session_id: parent.session_id.clone(),
                title: Some("Branched after step 1".into()),
                cursor_id: Some(cursor_id.clone()),
                files: ForkFilesMode::Checkpoint,
            },
            Some("local"),
        )
        .await
        .unwrap();
    let fork_cp = wait_state(&host, &fork_cp.session_id, SessionState::Idle).await;
    assert_eq!(fork_cp.title.as_deref(), Some("Branched after step 1"));
    let cp_wt = fork_cp.worktree.as_ref().unwrap();
    assert_eq!(
        std::fs::read_to_string(Path::new(&cp_wt.path).join("step1.txt")).unwrap(),
        "first-version"
    );
    assert!(
        !Path::new(&cp_wt.path).join("step2.txt").exists(),
        "checkpoint rewind must exclude step2.txt created after the cursor"
    );

    // Copied transcript in SQLite: has Turn 1, omits Turn 2, includes fork boundary.
    let cp_events = host
        .ctx
        .store
        .events_after(&fork_cp.session_id, 0, 1000)
        .unwrap();
    let prompts: Vec<&str> = cp_events
        .iter()
        .filter(|e| e.kind == EventType::Prompt)
        .filter_map(|e| e.payload["text"].as_str())
        .collect();
    assert_eq!(prompts, vec!["write step1.txt first-version"]);
    assert!(cp_events.iter().any(|e| {
        e.kind == EventType::SessionState
            && e.payload["state"] == "created"
            && e.payload["forked_from"]["session_id"] == parent.session_id
    }));

    // Ask the checkpoint-forked agent what it recalls: ONLY Turn 1, not Turn 2!
    let recall_ev = send_and_wait(&host, &fork_cp.session_id, "recall").await;
    let reply = recall_ev
        .iter()
        .find(|e| e.kind == EventType::AgentMessage)
        .and_then(|e| e.payload["text"].as_str())
        .unwrap_or_default();
    assert!(
        reply.contains("write step1.txt first-version"),
        "expected Turn 1 in recall: {reply}"
    );
    assert!(
        !reply.contains("step2.txt"),
        "Turn 2 leaked into cursor-forked agent: {reply}"
    );

    // Stats must NOT double-count inherited turns: 2 parent turns + 1 recall turn = 3 total.
    let all_sessions = host.ctx.store.session_list(None).unwrap();
    let stat_events = host.ctx.store.stat_events(None).unwrap();
    let stats = agenthost_host::stats::compute(
        &all_sessions,
        &stat_events,
        &StatsParams {
            since: None,
            day_start: None,
            days: 0,
        },
        agenthost_host::util::now_ms(),
    );
    assert_eq!(
        stats.now.turns, 3,
        "inherited turns must not be double-counted in stats"
    );

    // Archiving parent cleans up its checkpoint refs and clears has_checkpoint,
    // while still allowing a regular fork from the archived parent's branch.
    host.sessions
        .set_archived(&parent.session_id, true)
        .await
        .unwrap();
    let after_arch = host
        .sessions
        .fork_preview(SessionForkPreviewParams {
            session_id: parent.session_id.clone(),
            cursor_id: Some(cursor_id.clone()),
        })
        .await
        .unwrap();
    assert!(!after_arch.has_checkpoint);

    let fork_archived = host
        .sessions
        .fork(
            SessionForkParams {
                session_id: parent.session_id.clone(),
                title: None,
                cursor_id: None,
                files: ForkFilesMode::LastCommit,
            },
            Some("local"),
        )
        .await
        .unwrap();
    wait_state(&host, &fork_archived.session_id, SessionState::Idle).await;

    host.sessions.shutdown();
}

#[tokio::test]
async fn fork_refuses_non_forkable_agent_empty_and_running_session() {
    // 1) Non-forkable agent (FAKE_AGENT_NO_FORK=1) is refused.
    let dir1 = tempdir();
    let (host1, ws1, _) = open(dir1.path(), |cfg| {
        cfg.agent_env_overrides
            .push(("FAKE_AGENT_NO_FORK".into(), "1".into()));
    });
    let s1 = host1
        .sessions
        .create(
            SessionCreateParams {
                workspace_id: ws1,
                agent: AgentKind::Fake,
                profile_id: None,
                title: None,
                note_id: None,
            },
            Some("local"),
        )
        .await
        .unwrap();
    wait_state(&host1, &s1.session_id, SessionState::Idle).await;
    send_and_wait(&host1, &s1.session_id, "hello").await;
    let err = host1
        .sessions
        .fork(
            SessionForkParams {
                session_id: s1.session_id.clone(),
                title: None,
                cursor_id: None,
                files: ForkFilesMode::LastCommit,
            },
            Some("local"),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::INVALID_STATE);
    host1.sessions.shutdown();

    // 2) Forkable agent refuses empty sessions and running sessions.
    let dir2 = tempdir();
    let (host2, ws2, _) = open(dir2.path(), |_| {});
    let s2 = host2
        .sessions
        .create(
            SessionCreateParams {
                workspace_id: ws2,
                agent: AgentKind::Fake,
                profile_id: None,
                title: None,
                note_id: None,
            },
            Some("local"),
        )
        .await
        .unwrap();
    wait_state(&host2, &s2.session_id, SessionState::Idle).await;

    let err_empty = host2
        .sessions
        .fork(
            SessionForkParams {
                session_id: s2.session_id.clone(),
                title: None,
                cursor_id: None,
                files: ForkFilesMode::LastCommit,
            },
            Some("local"),
        )
        .await
        .unwrap_err();
    assert_eq!(err_empty.code, codes::INVALID_STATE);

    host2
        .sessions
        .prompt(
            SessionPromptParams {
                session_id: s2.session_id.clone(),
                prompt_id: uuid::Uuid::new_v4().to_string(),
                text: "sleep 3".into(),
                attachments: vec![],
            },
            "local",
        )
        .unwrap();
    wait_state(&host2, &s2.session_id, SessionState::Running).await;
    let err_busy = host2
        .sessions
        .fork(
            SessionForkParams {
                session_id: s2.session_id.clone(),
                title: None,
                cursor_id: None,
                files: ForkFilesMode::LastCommit,
            },
            Some("local"),
        )
        .await
        .unwrap_err();
    assert_eq!(err_busy.code, codes::INVALID_STATE);
    host2.sessions.shutdown();
}
