//! Signing an agent in through the client API, in process: the fake agent's
//! login command runs in a real pseudo-terminal, shaped like Claude Code's
//! (a page as a terminal link, then a prompt for the page's code).

mod common;

use agenthost_host::api::{serve_connection, Principal};
use agenthost_host::Host;
use agenthost_proto::jsonrpc::codes;
use agenthost_proto::methods::{self as m, Capability};
use agenthost_proto::*;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

fn tempdir() -> tempfile::TempDir {
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    tempfile::Builder::new().prefix("ah").tempdir_in(root).unwrap()
}

struct Client {
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<String>,
    next: u64,
    notes: Vec<Notification>,
}

impl Client {
    async fn connect(host: &Arc<Host>, principal: Principal) -> Client {
        let (tx, in_rx) = mpsc::channel(256);
        let (out_tx, rx) = mpsc::channel(1024);
        tokio::spawn(serve_connection(host.clone(), principal, in_rx, out_tx));
        let mut c = Client { tx, rx, next: 0, notes: vec![] };
        c.call(m::HELLO, json!({"protocol_version": PROTOCOL_VERSION, "client_name": "test", "client_version": "0"})).await.unwrap();
        c
    }

    async fn phone(host: &Arc<Host>) -> Client {
        Self::connect(host, Principal { device_id: Some("dev_phone".into()), capabilities: Capability::phone(), label: "phone".into() }).await
    }

    async fn recv(&mut self) -> Message {
        let line = tokio::time::timeout(Duration::from_secs(20), self.rx.recv()).await.expect("the host went quiet").expect("the connection closed");
        Message::parse(&line).unwrap()
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next += 1;
        let id = json!(self.next);
        self.tx.send(Message::Request(Request::new(id.clone(), method, params)).to_json()).await.unwrap();
        loop {
            match self.recv().await {
                Message::Response(r) if r.id == id => {
                    return match r.error {
                        Some(e) => Err(e),
                        None => Ok(r.result.unwrap_or(Value::Null)),
                    }
                }
                Message::Notification(n) => self.notes.push(n),
                _ => {}
            }
        }
    }

    async fn start(&mut self) -> AgentLogin {
        serde_json::from_value(self.call(m::AGENT_LOGIN_START, json!({"agent": "fake"})).await.unwrap()).unwrap()
    }

    /// The next news of a sign-in.
    async fn login_changed(&mut self) -> AgentLogin {
        loop {
            let n = if self.notes.is_empty() {
                match self.recv().await {
                    Message::Notification(n) => n,
                    _ => continue,
                }
            } else {
                self.notes.remove(0)
            };
            if n.method == m::N_AGENT_LOGIN_CHANGED {
                return serde_json::from_value(n.params).unwrap();
            }
        }
    }

    /// News of `id` until it is over.
    async fn end_of(&mut self, id: &str) -> AgentLogin {
        loop {
            let l = self.login_changed().await;
            if l.login_id == id && l.state.finished() {
                return l;
            }
        }
    }
}

/// What the fake login command was started with.
fn started_with(host: &Host) -> Value {
    let file = host.ctx.cfg.home_dir.join(".fake-agent/login.json");
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

fn alive(pid: i64) -> bool {
    // A zombie counts as gone: only its parent's wait is missing.
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => !s.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'),
        Err(_) => unsafe { libc::kill(pid as i32, 0) == 0 },
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_signs_an_agent_in() {
    let dir = tempdir();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut phone = Client::phone(&host).await;
    let mut desktop = Client::connect(&host, Principal::local()).await;

    // The host says which logins can be signed in from the app.
    let info: HostInfo = serde_json::from_value(phone.call(m::HOST_INFO, Value::Null).await.unwrap()).unwrap();
    let fake = info.agents.iter().find(|a| a.agent == AgentKind::Fake).unwrap();
    assert!(fake.sign_in);
    assert!(info.protocol_version >= 17);

    let login = phone.start().await;
    assert_eq!(login.state, AgentLoginState::Waiting);
    assert_eq!(login.url.as_deref(), Some("https://fake-agent.example/oauth/authorize?state=fake"));
    assert!(login.wants_code);
    assert_eq!((login.agent, login.profile_id.as_str()), (AgentKind::Fake, "fake"));
    // Nobody is at the computer: the page must not open on its screen.
    let browser = started_with(&host)["browser"].as_str().unwrap().to_string();
    assert!(browser.ends_with("/true"), "{browser}");
    assert!(!host.ctx.cfg.home_dir.join(".fake-agent/auth.json").exists());

    // Not a code: nothing is typed.
    for bad in ["", "   ", "two words", "line\nbreak", "\u{3}"] {
        let e = phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": bad})).await.unwrap_err();
        assert_eq!(e.code, codes::INVALID_PARAMS, "{bad:?}");
    }

    // The code from the page, with the blanks a paste brings.
    let v = phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": " good-code\n"})).await.unwrap();
    let checking: AgentLogin = serde_json::from_value(v).unwrap();
    assert_eq!(checking.state, AgentLoginState::Checking);

    // Every client hears how it went.
    let done = phone.end_of(&login.login_id).await;
    assert_eq!(done.state, AgentLoginState::Done);
    assert_eq!(done.message, None);
    assert_eq!(desktop.end_of(&login.login_id).await.state, AgentLoginState::Done);
    assert!(host.ctx.cfg.home_dir.join(".fake-agent/auth.json").exists());

    // It is over: there is nothing to give a code to any more.
    let e = phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": "good-code"})).await.unwrap_err();
    assert_eq!(e.code, codes::NOT_FOUND);
    // Cancelling it now is harmless.
    phone.call(m::AGENT_LOGIN_CANCEL, json!({"login_id": login.login_id})).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_code_fails_in_the_agent_s_words_and_a_new_sign_in_works() {
    let dir = tempdir();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut phone = Client::phone(&host).await;

    let login = phone.start().await;
    phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": "wrong-code"})).await.unwrap();
    let failed = phone.end_of(&login.login_id).await;
    assert_eq!(failed.state, AgentLoginState::Failed);
    assert_eq!(failed.message.as_deref(), Some("That code wasn't accepted."));
    assert!(!host.ctx.cfg.home_dir.join(".fake-agent/auth.json").exists());

    let again = phone.start().await;
    assert_ne!(again.login_id, login.login_id);
    phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": again.login_id, "code": "good-code"})).await.unwrap();
    assert_eq!(phone.end_of(&again.login_id).await.state, AgentLoginState::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_again_joins_the_waiting_sign_in_and_cancel_ends_its_command() {
    let dir = tempdir();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut desktop = Client::connect(&host, Principal::local()).await;
    let mut phone = Client::phone(&host).await;

    // At the computer the page may open in its browser: BROWSER is left alone.
    let login = desktop.start().await;
    assert_eq!(started_with(&host)["browser"].as_str().map(String::from), std::env::var("BROWSER").ok());

    let same = phone.start().await;
    assert_eq!(same.login_id, login.login_id);
    assert_eq!(same.url, login.url);

    let pid = {
        let audit = std::fs::read_to_string(host.ctx.cfg.logs_dir().join("audit.jsonl")).unwrap();
        // Neither the page nor a code is ever logged.
        assert!(!audit.contains("fake-agent.example"), "{audit}");
        let line = audit.lines().rev().find(|l| l.contains("agent.login_start")).unwrap().to_string();
        let v: Value = serde_json::from_str(&line).unwrap();
        v["detail"]["pid"].as_i64().unwrap_or_else(|| panic!("{line}"))
    };
    assert!(alive(pid));

    phone.call(m::AGENT_LOGIN_CANCEL, json!({"login_id": login.login_id})).await.unwrap();
    assert_eq!(desktop.end_of(&login.login_id).await.state, AgentLoginState::Cancelled);
    for _ in 0..100 {
        if !alive(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(pid), "the login command outlived its sign-in");

    // A new one starts from scratch.
    let again = phone.start().await;
    assert_ne!(again.login_id, login.login_id);
    phone.call(m::AGENT_LOGIN_CANCEL, json!({"login_id": again.login_id})).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_sign_in_needs_the_computer_says_so() {
    let dir = tempdir();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut phone = Client::phone(&host).await;

    let info: HostInfo = serde_json::from_value(phone.call(m::HOST_INFO, Value::Null).await.unwrap()).unwrap();
    for a in info.agents.iter().filter(|a| a.agent != AgentKind::Fake && !a.installed) {
        // Not installed (in a test host, little is): nothing to sign in with.
        assert!(!a.sign_in, "{:?}", a.agent);
    }
    let e = phone.call(m::AGENT_LOGIN_START, json!({"agent": "codex"})).await.unwrap_err();
    assert_eq!(e.code, codes::UNAVAILABLE);
    let e = phone.call(m::AGENT_LOGIN_START, json!({"agent": "fake", "profile_id": "prof_nope"})).await.unwrap_err();
    assert_eq!(e.code, codes::NOT_FOUND);
}

/// The real Claude Code, as far as it goes without an account: its page is
/// read and a wrong code fails in its words. Needs the network and a host's
/// installed tools: run with `AGENTHOST_TEST_CLAUDE_TOOLS=<host data>/tools`.
/// The login is made in a throwaway home, never yours.
#[tokio::test(flavor = "multi_thread")]
async fn the_real_claude_shows_its_page_and_refuses_a_wrong_code() {
    let Some(tools) = std::env::var_os("AGENTHOST_TEST_CLAUDE_TOOLS") else { return };
    let dir = tempdir();
    let mut cfg = common::test_config(dir.path());
    cfg.tools_dir = tools.into();
    let host = Host::open(cfg).unwrap();
    let mut phone = Client::phone(&host).await;

    let info: HostInfo = serde_json::from_value(phone.call(m::HOST_INFO, Value::Null).await.unwrap()).unwrap();
    let claude = info.agents.iter().find(|a| a.agent == AgentKind::Claude).unwrap();
    assert!(claude.sign_in && !claude.logged_in, "{claude:?}");

    let v = phone.call(m::AGENT_LOGIN_START, json!({"agent": "claude"})).await.unwrap();
    let login: AgentLogin = serde_json::from_value(v).unwrap();
    assert_eq!(login.state, AgentLoginState::Waiting);
    assert!(login.wants_code);
    let url = login.url.clone().unwrap();
    assert!(url.starts_with("https://claude."), "{url}");
    assert!(url.contains("code_challenge=") && url.contains("redirect_uri="), "{url}");

    phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": "not-a-real-code#state"})).await.unwrap();
    let failed = phone.end_of(&login.login_id).await;
    assert_eq!(failed.state, AgentLoginState::Failed);
    let why = failed.message.unwrap();
    println!("claude said: {why}");
    assert!(why.starts_with("That code wasn't accepted") && !why.contains("not-a-real-code"), "{why}");
    assert!(!host.ctx.cfg.home_dir.join(".claude/.credentials.json").exists());
}

/// A stand-in for `opencode` 2.4: `--version`, and `auth login opencode
/// --standalone --method key`, which draws its prompt with cursor moves for
/// spaces and takes the key from the terminal. "good-key" is accepted (and
/// kept as an OpenCode 1 `auth.json` would keep it); anything else is not.
fn fake_opencode(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("opencode");
    let script = r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "2.4.5"; exit 0; fi
echo "$@" > "$HOME/opencode-args.txt"
data="${XDG_DATA_HOME:-$HOME/.local/share}/opencode"
printf '\342\224\214  Connect an integration\r\n\342\224\202\r\n\342\227\206  API\033[1Ckey\033[1C(service\033[1Caccount)\r\n'
read -r key
if [ "$key" = "good-key" ]; then
  mkdir -p "$data" && printf '{"opencode":{"type":"api","key":"%s"}}' "$key" > "$data/auth.json"
  printf '\342\227\207  Connected to OpenCode\r\n\342\224\224  Done\r\n'
  exit 0
fi
printf '\342\226\240  That key was refused\r\n\342\224\224  Failed\r\n'
exit 1
"#;
    std::fs::write(&p, script).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_signs_opencode_in_with_an_api_key() {
    let dir = tempdir();
    let bin = fake_opencode(dir.path());
    std::env::set_var("AGENTHOST_OPENCODE_BIN", &bin);
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut phone = Client::phone(&host).await;
    let opencode = |info: &HostInfo| info.agents.iter().find(|a| a.agent == AgentKind::Opencode).unwrap().clone();

    let info: HostInfo = serde_json::from_value(phone.call(m::HOST_INFO, Value::Null).await.unwrap()).unwrap();
    let before = opencode(&info);
    assert!(before.sign_in && !before.logged_in, "{before:?}");

    // The dashboard to make a key on, and a key to paste: shown as a secret.
    let login: AgentLogin = serde_json::from_value(phone.call(m::AGENT_LOGIN_START, json!({"agent": "opencode"})).await.unwrap()).unwrap();
    assert_eq!(login.state, AgentLoginState::Waiting);
    assert_eq!(login.url.as_deref(), Some("https://opencode.ai/auth"));
    assert!(login.wants_code);
    assert_eq!(login.answer, AgentLoginAnswer::ApiKey);
    let args = std::fs::read_to_string(host.ctx.cfg.home_dir.join("opencode-args.txt")).unwrap();
    assert_eq!(args.trim(), "auth login opencode --standalone --method key");

    // A refused key fails in OpenCode's words, without the key.
    phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": "sk-wrong"})).await.unwrap();
    let failed = phone.end_of(&login.login_id).await;
    assert_eq!(failed.message.as_deref(), Some("That key was refused"));

    let again: AgentLogin = serde_json::from_value(phone.call(m::AGENT_LOGIN_START, json!({"agent": "opencode"})).await.unwrap()).unwrap();
    phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": again.login_id, "code": "good-key"})).await.unwrap();
    assert_eq!(phone.end_of(&again.login_id).await.state, AgentLoginState::Done);
    let info: HostInfo = serde_json::from_value(phone.call(m::HOST_INFO, Value::Null).await.unwrap()).unwrap();
    assert!(opencode(&info).logged_in);
    let audit = std::fs::read_to_string(host.ctx.cfg.logs_dir().join("audit.jsonl")).unwrap();
    assert!(!audit.contains("good-key") && !audit.contains("sk-wrong"), "a key was logged");
    std::env::remove_var("AGENTHOST_OPENCODE_BIN");
}

/// The real OpenCode (2.4 or newer) on this computer, in a throwaway home:
/// a key typed into its own sign-in ends up as its login. It doesn't check
/// keys, so a made-up one does. Run with `AGENTHOST_TEST_OPENCODE=1`.
#[tokio::test(flavor = "multi_thread")]
async fn the_real_opencode_takes_a_key() {
    if std::env::var_os("AGENTHOST_TEST_OPENCODE").is_none() {
        return;
    }
    let dir = tempdir();
    let host = Host::open(common::test_config(dir.path())).unwrap();
    let mut phone = Client::phone(&host).await;
    let login: AgentLogin = serde_json::from_value(phone.call(m::AGENT_LOGIN_START, json!({"agent": "opencode"})).await.unwrap()).unwrap();
    assert_eq!((login.state, login.answer), (AgentLoginState::Waiting, AgentLoginAnswer::ApiKey));
    phone.call(m::AGENT_LOGIN_CODE, json!({"login_id": login.login_id, "code": "sk-made-up-for-a-test"})).await.unwrap();
    let end = phone.end_of(&login.login_id).await;
    assert_eq!(end.state, AgentLoginState::Done, "{end:?}");
    let data = host.ctx.cfg.home_dir.join(".local/share/opencode");
    assert_eq!(agenthost_host::agents::opencode_logins(&data), vec!["opencode"]);
    let info: HostInfo = serde_json::from_value(phone.call(m::HOST_INFO, Value::Null).await.unwrap()).unwrap();
    assert!(info.agents.iter().any(|a| a.agent == AgentKind::Opencode && a.logged_in));
}
