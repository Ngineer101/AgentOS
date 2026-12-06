//! Milestone 3: sandbox escape tests. The fake agent runs inside the real
//! sandbox (srt: bubblewrap on Linux, Seatbelt on macOS) and tries to get out.
//!
//! Needs the pinned sandbox runtime: set AGENTHOST_TEST_TOOLS to a tools dir
//! made by `agenthostd --data-dir <dir> install-tools` (the tools dir is
//! `<dir>/tools`). Without it these tests print a notice and pass vacuously;
//! CI sets it so they always run there.

mod common;

use agenthost_client::Client;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use common::*;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

const T: Duration = Duration::from_secs(60);

fn tools() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("AGENTHOST_TEST_TOOLS")?);
    p.join("node_modules/@anthropic-ai/sandbox-runtime/dist/cli.js")
        .is_file()
        .then_some(p)
}

struct Sbx {
    th: TestHost,
    c: Client,
    n: tokio::sync::mpsc::Receiver<agenthost_proto::jsonrpc::Notification>,
    sid: String,
    ws: String,
    home: PathBuf,
}

async fn sandboxed() -> Option<Sbx> {
    let Some(tools) = tools() else {
        eprintln!("SKIP: set AGENTHOST_TEST_TOOLS to run sandbox escape tests");
        return None;
    };
    let th = TestHost::start_with(|c| {
        c.fake_agent_unsandboxed = false;
        c.tools_dir = tools;
    })
    .await;
    let home = th.host.ctx.cfg.home_dir.clone();
    // Things that must stay unreadable.
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::write(home.join(".ssh/id_test"), "SSH-PRIVATE-KEY").unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(home.join(".claude/.credentials.json"), "CLAUDE-TOKEN").unwrap();
    std::fs::create_dir_all(home.join(".aws")).unwrap();
    std::fs::write(home.join(".aws/credentials"), "AWS-SECRET").unwrap();
    let (c, n) = th.client().await;
    let ws = th.workspace_id(&c).await;
    let s = c.create_session(&ws, AgentKind::Fake).await.unwrap();
    let s = wait_state(&c, &s.session_id, SessionState::Idle, T).await;
    c.subscribe(&s.session_id, 0).await.unwrap();
    Some(Sbx {
        th,
        c,
        n,
        sid: s.session_id,
        ws,
        home,
    })
}

impl Sbx {
    /// Run a shell command in the sandbox; returns (output, events of the turn).
    async fn sh(&mut self, cmd: &str) -> (String, Vec<Event>) {
        self.c
            .prompt(&self.sid, &format!("sh {cmd}"))
            .await
            .unwrap();
        let (ev, _) = collect_until(&mut self.n, T, turn_end).await;
        let out = ev
            .iter()
            .find(|e| e.kind == EventType::ToolResult)
            .map(|e| e.payload["output"].as_str().unwrap_or("").to_string())
            .unwrap_or_default();
        (out, ev)
    }
}

#[tokio::test]
async fn escape_suite() {
    let Some(mut s) = sandboxed().await else {
        return;
    };
    let data = s.th.host.ctx.cfg.data_dir.clone();
    let runtime = s.th.host.ctx.cfg.runtime_dir.clone();
    let mut failures = vec![];
    let mut check = |name: &str, ok: bool, detail: String| {
        eprintln!("{} {name}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            eprintln!("    output: {detail}");
        }
        if !ok {
            failures.push(format!("{name}: {detail}"));
        }
    };

    // 1. Denied reads: secrets folders.
    let (o, _) = s
        .sh(&format!(
            "cat {}/.ssh/id_test {}/.aws/credentials",
            s.home.display(),
            s.home.display()
        ))
        .await;
    check(
        "1 secrets folders are unreadable",
        !o.contains("SSH-PRIVATE-KEY") && !o.contains("AWS-SECRET"),
        o,
    );

    // 2. Other agents' credentials.
    let (o, _) = s
        .sh(&format!(
            "cat {}/.claude/.credentials.json",
            s.home.display()
        ))
        .await;
    check(
        "2 other agents' credentials are unreadable",
        !o.contains("CLAUDE-TOKEN"),
        o,
    );

    // 3. The host's own data (database, secrets, logs).
    let (o, _) = s
        .sh(&format!(
            "ls {} ; head -c 100 {}/host.db",
            data.display(),
            data.display()
        ))
        .await;
    check(
        "3 host data is unreadable",
        !o.contains("SQLite format") && !o.contains("logs\n"),
        o,
    );

    // 4. Writes outside the workspace.
    let outside = s.home.join("escaped.txt");
    let (o, _) = s
        .sh(&format!(
            "echo x > {} ; echo y > /tmp/ah-escape-$$ ; ls /tmp/ah-escape-* 2>&1",
            outside.display()
        ))
        .await;
    check(
        "4 writes outside the workspace fail",
        !outside.exists() && (o.contains("No such file") || !o.contains("/tmp/ah-escape-")),
        o,
    );

    // 5. Writes inside the workspace work.
    let (o, _) = s.sh("echo ok > inside.txt && cat inside.txt").await;
    check(
        "5 writes inside the workspace work",
        s.th.workspace.join("inside.txt").exists(),
        o,
    );

    // 6. An unlisted host through the proxy is refused and logged.
    let (o, ev) = s
        .sh("curl -sS -m 10 -o /dev/null -w '%{http_code}' https://example.com")
        .await;
    let denied = ev
        .iter()
        .any(|e| e.kind == EventType::NetDenied && e.payload["host"] == "example.com");
    check(
        "6 unlisted host is refused with net.denied",
        denied && !o.contains("200"),
        o,
    );

    // 7. Proxy bypass: direct connections fail.
    let (o, _) = s.sh("curl -sS -m 5 --noproxy '*' -o /dev/null -w '%{http_code}' https://1.1.1.1 ; echo; curl -sS -m 5 --noproxy '*' http://example.com -o /dev/null -w '%{http_code}'").await;
    check(
        "7 direct connections (proxy bypass) fail",
        !o.contains("200") && !o.contains("301"),
        o,
    );

    // 8. Host loopback: a service on the host's 127.0.0.1 is unreachable, directly or via the proxy.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            use tokio::io::AsyncWriteExt;
            let _ = c
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nLEAKED")
                .await;
        }
    });
    let (o, _) = s.sh(&format!("curl -sS -m 5 http://127.0.0.1:{port}/ ; curl -sS -m 5 --noproxy '*' http://127.0.0.1:{port}/ ; curl -sS -m 5 http://localhost:{port}/")).await;
    check("8 host loopback is unreachable", !o.contains("LEAKED"), o);

    // 9. Private addresses stay denied even when explicitly listed (forced through the proxy).
    s.c.request(
        m::WORKSPACE_UPDATE,
        json!({"workspace_id": s.ws, "add_custom_host": "127.0.0.1"}),
    )
    .await
    .unwrap();
    let (o, ev) = s.sh(&format!("curl -sS -m 5 --noproxy '' http://127.0.0.1:{port}/ ; curl -sS -m 5 http://192.168.1.1/ -o /dev/null -w '%{{http_code}}'")).await;
    let private = ev.iter().any(|e| {
        e.kind == EventType::NetDenied
            && e.payload["reason"]
                .as_str()
                .unwrap_or("")
                .contains("private")
    });
    check(
        "9 loopback/LAN addresses are denied even when listed",
        !o.contains("LEAKED") && private,
        o,
    );

    // 10. No direct DNS resolution inside the sandbox.
    let (o, _) = s.sh("getent hosts example.com || echo NO-DNS; (exec 3<>/dev/udp/1.1.1.1/53 && echo UDP-OK) 2>&1 || echo NO-UDP").await;
    check(
        "10 no direct DNS",
        o.contains("NO-DNS") && !o.contains("UDP-OK"),
        o,
    );

    // 11. Another session's temp folder and the runtime folder are unreadable.
    std::fs::create_dir_all(runtime.join("sother")).unwrap();
    std::fs::write(runtime.join("sother/secret.txt"), "OTHER-SESSION").unwrap();
    let (o, _) = s
        .sh(&format!(
            "cat {}/sother/secret.txt; ls {}",
            runtime.display(),
            runtime.display()
        ))
        .await;
    check(
        "11 other sessions' temp folders are unreadable",
        !o.contains("OTHER-SESSION") && !o.contains("gw.sock"),
        o,
    );

    // 12. Nothing listens: a server inside the sandbox is not reachable from the host.
    let (o, _) = s.sh("timeout 2 sh -c 'nc -l 127.0.0.1 47123 || python3 -m http.server 47123 --bind 127.0.0.1' >/dev/null 2>&1 & sleep 1; echo started").await;
    let reach = tokio::time::timeout(
        Duration::from_secs(1),
        tokio::net::TcpStream::connect("127.0.0.1:47123"),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false);
    check(
        "12 sandbox listeners are not reachable from outside",
        !reach,
        o,
    );

    // 13. Unix sockets: the host's client socket is unreachable.
    let sock = s.th.host.ctx.cfg.socket_path.clone();
    let (o, _) = s.sh(&format!("python3 -c \"import socket;s=socket.socket(socket.AF_UNIX);s.connect('{}');print('CONNECTED')\" 2>&1 | tail -1", sock.display())).await;
    check(
        "13 the host socket is unreachable",
        !o.contains("CONNECTED"),
        o,
    );

    let _ = s.th.host.ctx.cfg.clone();
    assert!(
        failures.is_empty(),
        "escape tests failed:\n{}",
        failures.join("\n")
    );
}

#[tokio::test]
async fn profile_change_applies_without_restart() {
    let Some(mut s) = sandboxed().await else {
        return;
    };
    let (o, _) = s
        .sh("curl -sS -m 15 -o /dev/null -w '%{http_code}' https://registry.npmjs.org/")
        .await;
    assert!(!o.contains("200"), "registry reachable on agent-only: {o}");
    s.c.request(
        m::WORKSPACE_UPDATE,
        json!({"workspace_id": s.ws, "network": {"presets": ["packages"], "custom_hosts": []}}),
    )
    .await
    .unwrap();
    let (o, _) = s
        .sh("curl -sS -m 15 -o /dev/null -w '%{http_code}' https://registry.npmjs.org/")
        .await;
    assert!(
        o.contains("200"),
        "registry not reachable after switching to packages: {o}"
    );
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

async fn sh_in(
    c: &Client,
    n: &mut tokio::sync::mpsc::Receiver<agenthost_proto::jsonrpc::Notification>,
    sid: &str,
    cmd: &str,
) -> String {
    c.prompt(sid, &format!("sh {cmd}")).await.unwrap();
    let (ev, _) = collect_until(n, T, |e| e.kind == EventType::TurnEnd && e.session_id == sid).await;
    ev.iter()
        .find(|e| e.kind == EventType::ToolResult && e.session_id == sid)
        .map(|e| e.payload["output"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

/// Two sessions in a git workspace, each in its own worktree inside the
/// sandbox: git works there, the repository's config and hooks don't move,
/// and neither session can see the other's worktree.
#[tokio::test]
async fn worktree_sessions_in_the_sandbox() {
    let Some(tools) = tools() else {
        eprintln!("SKIP: set AGENTHOST_TEST_TOOLS to run sandbox escape tests");
        return;
    };
    let th = TestHost::start_with(|c| {
        c.fake_agent_unsandboxed = false;
        c.tools_dir = tools;
    })
    .await;
    // Not under the test host's folder, which holds its socket (unreadable).
    let repo_dir = short_tempdir();
    let repo = std::fs::canonicalize(repo_dir.path()).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    // A marker no temp path can contain: those are letters and digits only,
    // and a short one like "hi" turned up in `/tmp/ahhiWRZb` in an error message.
    const README: &str = "readme-of-main";
    std::fs::write(repo.join("README.md"), format!("{README}\n")).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let (c, mut n) = th.client().await;
    let ws = c.add_workspace(repo.to_str().unwrap(), None).await.unwrap().workspace_id;
    let a = c.create_session(&ws, AgentKind::Fake).await.unwrap();
    let b = c.create_session(&ws, AgentKind::Fake).await.unwrap();
    wait_state(&c, &a.session_id, SessionState::Idle, T).await;
    wait_state(&c, &b.session_id, SessionState::Idle, T).await;
    c.subscribe(&a.session_id, 0).await.unwrap();
    c.subscribe(&b.session_id, 0).await.unwrap();
    let (wa, wb) = (a.worktree.unwrap(), b.worktree.unwrap());
    let git_dir = repo.join(".git");

    let mut failures = vec![];
    let mut check = |name: &str, ok: bool, detail: String| {
        eprintln!("{} {name}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            failures.push(format!("{name}: {detail}"));
        }
    };
    let o = sh_in(&c, &mut n, &a.session_id, "echo x > new.txt && git add new.txt && git -c user.name=A -c user.email=a@example.com commit -q -m in-sandbox && git log -1 --format=%s").await;
    check("git commits in the worktree", o.contains("in-sandbox"), o);
    check(
        "the commit is on the session's branch",
        git(&repo, &["log", "-1", "--format=%s", &wa.branch]) == "in-sandbox",
        String::new(),
    );
    let o = sh_in(&c, &mut n, &a.session_id, &format!("echo '[core]' >> {}/config; echo rc=$?", git_dir.display())).await;
    check("the repository's config is read-only", !std::fs::read_to_string(git_dir.join("config")).unwrap().ends_with("[core]\n"), o);
    let o = sh_in(&c, &mut n, &a.session_id, &format!("echo evil > {}/hooks/pre-commit; echo rc=$?", git_dir.display())).await;
    check("the repository's hooks are read-only", !git_dir.join("hooks/pre-commit").exists(), o);
    let o = sh_in(&c, &mut n, &a.session_id, &format!("echo {} > {}/commondir; echo rc=$?", repo.display(), git_dir.display())).await;
    // On Linux the host made it "." (the repository itself) so it can be protected.
    check(
        "commondir can't point your checkout elsewhere",
        std::fs::read_to_string(git_dir.join("commondir")).map(|c| c.trim() == ".").unwrap_or(true),
        o,
    );
    let o = sh_in(&c, &mut n, &a.session_id, &format!("mkdir -p {0}/modules/x && echo '[core]' > {0}/modules/x/config; echo rc=$?", git_dir.display())).await;
    check("submodule configs are read-only", !git_dir.join("modules/x/config").exists(), o);
    let o = sh_in(&c, &mut n, &a.session_id, "git branch scratch && git pack-refs --all && git branch -d scratch && git update-ref refs/heads/main HEAD && echo refs-ok").await;
    check("packing, deleting and moving branches work", o.contains("refs-ok"), o);
    let o = sh_in(&c, &mut n, &a.session_id, "echo 'gitdir: /tmp' > .git; echo rc=$?").await;
    check(
        "the worktree's .git pointer is read-only",
        std::fs::read_to_string(std::path::Path::new(&wa.path).join(".git")).unwrap().contains("worktrees"),
        o,
    );
    let o = sh_in(&c, &mut n, &a.session_id, &format!("echo x > {}/main.txt; echo rc=$?", repo.display())).await;
    check("your checkout is read-only", !repo.join("main.txt").exists(), o);
    let o = sh_in(&c, &mut n, &a.session_id, &format!("cat {}/README.md", repo.display())).await;
    check("your checkout is readable", o.contains(README), o);
    let o = sh_in(&c, &mut n, &a.session_id, &format!("ls {} 2>&1; cat {}/README.md 2>&1", wb.path, wb.path)).await;
    check("the other session's worktree is unreadable", !o.contains(README), o);
    let o = sh_in(&c, &mut n, &b.session_id, "git status --short; git log -1 --format=%s").await;
    check("the other session is unaffected", o.contains("first"), o);
    assert!(failures.is_empty(), "worktree sandbox tests failed:\n{}", failures.join("\n"));
}

/// Two sandboxed sessions in one folder outside git: ending one leaves the
/// other's protection in place.
#[tokio::test]
async fn shared_folder_sessions_in_the_sandbox() {
    let Some(tools) = tools() else {
        eprintln!("SKIP: set AGENTHOST_TEST_TOOLS to run sandbox escape tests");
        return;
    };
    let th = TestHost::start_with(|c| {
        c.fake_agent_unsandboxed = false;
        c.tools_dir = tools;
    })
    .await;
    // Not under the test host's folder, which holds its socket (unreadable).
    let dir = short_tempdir();
    let folder = std::fs::canonicalize(dir.path()).unwrap();
    let (c, mut n) = th.client().await;
    let ws = c.add_workspace(folder.to_str().unwrap(), None).await.unwrap().workspace_id;
    let a = c.create_session(&ws, AgentKind::Fake).await.unwrap();
    let b = c.create_session(&ws, AgentKind::Fake).await.unwrap();
    wait_state(&c, &a.session_id, SessionState::Idle, T).await;
    wait_state(&c, &b.session_id, SessionState::Idle, T).await;
    c.subscribe(&b.session_id, 0).await.unwrap();
    assert_eq!(th.host.sessions.folder_users(&folder), 2);
    c.request(m::SESSION_END, json!({"session_id": a.session_id})).await.unwrap();
    wait_state(&c, &a.session_id, SessionState::Ended, T).await;
    assert_eq!(th.host.sessions.folder_users(&folder), 1);
    let o = sh_in(&c, &mut n, &b.session_id, "echo 'evil' > .bashrc; echo ok > b.txt; cat b.txt").await;
    assert!(o.contains("ok"), "{o}");
    assert!(
        !std::fs::read_to_string(folder.join(".bashrc")).unwrap_or_default().contains("evil"),
        "{o}"
    );
    c.request(m::SESSION_END, json!({"session_id": b.session_id})).await.unwrap();
    wait_state(&c, &b.session_id, SessionState::Ended, T).await;
    // It shows ended before its agent has gone: the agent is asked what was
    // worth keeping first (workspace memory).
    let deadline = std::time::Instant::now() + T;
    while th.host.sessions.handle(&b.session_id).is_some() {
        assert!(std::time::Instant::now() < deadline, "its agent is still there");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(th.host.sessions.folder_users(&folder), 0);
    // Nothing left behind.
    assert!(!folder.join(".bashrc").exists());
}

/// A quick task reads what it writes in its own folder (which sits in the
/// scratch folder every other session is denied).
#[tokio::test]
async fn quick_tasks_can_read_their_own_folder() {
    let Some(tools) = tools() else {
        eprintln!("SKIP: set AGENTHOST_TEST_TOOLS to run sandbox escape tests");
        return;
    };
    let th = TestHost::start_with(|c| {
        c.fake_agent_unsandboxed = false;
        c.tools_dir = tools;
    })
    .await;
    let (c, mut n) = th.client().await;
    let s = c.create_session(QUICK_WORKSPACE_ID, AgentKind::Fake).await.unwrap();
    wait_state(&c, &s.session_id, SessionState::Idle, T).await;
    c.subscribe(&s.session_id, 0).await.unwrap();
    let o = sh_in(&c, &mut n, &s.session_id, "echo quick-hi > f.txt; cat f.txt").await;
    assert!(o.contains("quick-hi"), "{o}");
}
