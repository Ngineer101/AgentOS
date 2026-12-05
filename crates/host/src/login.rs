//! Signing an agent in from any device (see `agenthost_proto::login`).
//!
//! The host runs the agent's own login command in a pseudo-terminal, as you,
//! outside any sandbox, and reads the sign-in page's address from what the
//! command prints. The client opens that page; the code it ends with comes
//! back through `agent.login_code` and is typed into the waiting command.
//! Nothing but that one line is ever written to the command, and neither the
//! page's address nor the code is logged.
//!
//! Each sign-in has two small threads (one reads the command's output, one
//! waits for it to end) and a timer that stops it after
//! [`LOGIN_TIMEOUT_SECS`].

use crate::agents::{self, AgentSpec};
use crate::bus::BusMsg;
use crate::config::HostConfig;
use crate::ctx::Ctx;
use crate::util::{new_id, now_ms};
use agenthost_proto::jsonrpc::{codes, RpcError};
use agenthost_proto::*;
use serde_json::json;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;

/// How long the login command gets to print its page.
const PAGE_WAIT: Duration = Duration::from_secs(20);
/// How long a stopped command gets to end before it is killed.
const KILL_AFTER: Duration = Duration::from_secs(2);
/// The most output kept from one login command.
const MAX_OUTPUT: usize = 64 * 1024;

/// How to run one agent's login command and read what it prints.
#[derive(Debug, Clone)]
pub struct Recipe {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// What the command prints when it waits for the page's code. `None`:
    /// the command finishes on its own once you signed in. Matched without
    /// spaces: some commands draw their prompt with cursor moves.
    pub code_prompt: Option<&'static str>,
    /// The page to show when the command prints none of its own (where to
    /// make an API key).
    pub page: Option<&'static str>,
    pub answer: AgentLoginAnswer,
}

/// Where OpenCode's API keys are made (OpenCode Zen / Console).
pub const OPENCODE_KEYS_PAGE: &str = "https://opencode.ai/auth";

/// The `claude` the host installed with its adapter (the one sessions run),
/// else the one on the host's `PATH`.
fn claude_cli(cfg: &HostConfig) -> Option<PathBuf> {
    let dir = cfg.tools_dir.join("node_modules/@anthropic-ai");
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("claude-agent-sdk-"))
        .map(|e| e.path().join("claude"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.into_iter().next().or_else(|| on_path("claude"))
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The login command for one login of an agent, for the agents whose
/// sign-in can be finished from another device.
pub fn recipe(spec: &AgentSpec, cfg: &HostConfig) -> Option<Recipe> {
    if spec.profile_problem.is_some() {
        return None;
    }
    // A profile's login lives in its own folder.
    let profile_env = || -> Vec<(String, String)> {
        match (&spec.profile, spec.kind.profile_env()) {
            (Some(p), Some(var)) => vec![(var.to_string(), p.config_dir.clone())],
            _ => vec![],
        }
    };
    match spec.kind {
        AgentKind::Claude => Some(Recipe {
            program: claude_cli(cfg)?,
            args: vec!["auth".into(), "login".into()],
            env: profile_env(),
            code_prompt: Some("Paste code here"),
            page: None,
            answer: AgentLoginAnswer::Code,
        }),
        // OpenCode's own account takes an API key from its dashboard. Its
        // own process, not the background service, writes the login.
        AgentKind::Opencode if spec.program.is_file() => Some(Recipe {
            program: spec.program.clone(),
            args: ["auth", "login", "opencode", "--standalone", "--method", "key"].map(String::from).to_vec(),
            env: spec.env.iter().cloned().chain(profile_env()).collect(),
            code_prompt: Some("API key"),
            page: Some(OPENCODE_KEYS_PAGE),
            answer: AgentLoginAnswer::ApiKey,
        }),
        AgentKind::Fake => Some(Recipe {
            program: spec.program.clone(),
            args: vec!["login".into()],
            env: spec.env.iter().cloned().chain(profile_env()).collect(),
            code_prompt: Some("Paste code here"),
            page: None,
            answer: AgentLoginAnswer::Code,
        }),
        _ => None,
    }
}

/// What a terminal would show of `raw`: escape sequences (colours, links,
/// cursor moves) removed.
pub fn plain_text(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            // CSI: parameters, then one final byte. Moving the cursor
            // forward is how some commands draw a space.
            Some('[') => {
                let mut params = String::new();
                for c in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        if c == 'C' {
                            let n = params.parse::<usize>().unwrap_or(1).clamp(1, 8);
                            out.extend(std::iter::repeat_n(' ', n));
                        }
                        break;
                    }
                    params.push(c);
                }
            }
            // OSC (a link, a title): up to BEL or ESC \.
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        it.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The first web address in `text` that is known to be whole (something
/// follows it).
pub fn find_url(text: &str) -> Option<String> {
    let start = text.find("https://")?;
    let rest = &text[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c.is_control())?;
    let url = &rest[..end];
    (url.len() > "https://".len()).then(|| url.to_string())
}

/// `text` without whitespace.
fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Why the command failed, in its own last words.
fn failure_message(text: &str, prompt: Option<&str>, code: Option<&str>, status: &str) -> String {
    // What came after the last prompt, without the code the terminal echoed.
    let mut tail = match prompt.and_then(|p| text.rfind(p).map(|i| &text[i + p.len()..])) {
        // The rest of the prompt ("… if prompted > ") is not the answer.
        Some(t) => match t.lines().next().and_then(|first| first.find("> ")) {
            Some(i) => t[i + 2..].to_string(),
            None => t.to_string(),
        },
        None => text.to_string(),
    };
    if let Some(code) = code.filter(|c| !c.is_empty()) {
        tail = tail.replace(code, "");
    }
    // Drawn prompts frame their lines ("│", "■  …", "└  Failed"): the frame
    // and its closing word are not the reason.
    let line = tail
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || "│┃└┌├◆◇■▪●○◒◐◓◑".contains(c)))
        .filter(|l| !l.is_empty() && !matches!(*l, "Failed" | "Cancelled" | "Done"))
        .next_back()
        .unwrap_or("");
    let line = line.strip_prefix("Login failed:").map(str::trim).unwrap_or(line);
    if line.is_empty() {
        format!("the sign-in command ended ({status})")
    } else {
        line.chars().take(400).collect()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Login {
    pid: i32,
    /// The command's terminal, to type the code into.
    input: Mutex<File>,
    state: Mutex<AgentLogin>,
    /// The code that was typed, to keep it out of a failure's message.
    code: Mutex<Option<String>>,
    exited: AtomicBool,
    wake: watch::Sender<u64>,
    ctx: Arc<Ctx>,
}

impl Login {
    fn get(&self) -> AgentLogin {
        lock(&self.state).clone()
    }

    /// Change the sign-in and tell every client. A finished one stays as it is.
    fn set(&self, f: impl FnOnce(&mut AgentLogin)) -> AgentLogin {
        let now = {
            let mut g = lock(&self.state);
            if g.state.finished() {
                return g.clone();
            }
            let before = g.clone();
            f(&mut g);
            if *g == before {
                return before;
            }
            g.clone()
        };
        self.wake.send_modify(|n| *n += 1);
        self.ctx.bus.publish(BusMsg::AgentLoginChanged(now.clone()));
        now
    }

    /// Hang up on the command and its children; kill what is left a moment later.
    fn stop(self: &Arc<Self>) {
        let signal = |pid: i32, sig: libc::c_int| {
            // SAFETY: plain signals to the command's own process group.
            unsafe { libc::kill(-pid, sig) };
        };
        if self.exited.load(Ordering::SeqCst) {
            return;
        }
        signal(self.pid, libc::SIGHUP);
        signal(self.pid, libc::SIGTERM);
        let me = self.clone();
        let _ = std::thread::Builder::new().name("login-kill".into()).spawn(move || {
            std::thread::sleep(KILL_AFTER);
            if !me.exited.load(Ordering::SeqCst) {
                signal(me.pid, libc::SIGKILL);
            }
        });
    }
}

pub struct Logins {
    ctx: Arc<Ctx>,
    list: Arc<Mutex<Vec<Arc<Login>>>>,
}

impl Logins {
    pub fn new(ctx: Arc<Ctx>) -> Arc<Self> {
        Arc::new(Self { ctx, list: Default::default() })
    }

    fn find(&self, id: &str) -> Result<Arc<Login>, RpcError> {
        lock(&self.list)
            .iter()
            .find(|l| lock(&l.state).login_id == id)
            .cloned()
            .ok_or_else(|| RpcError::not_found("that sign-in is over; start again"))
    }

    /// `agent.login_start`. `here`: asked for at the computer itself, so the
    /// page may open in its browser.
    pub async fn start(&self, p: AgentLoginStartParams, here: bool, who: &str) -> Result<AgentLogin, RpcError> {
        let cfg = &self.ctx.cfg;
        if p.agent == AgentKind::Fake && !cfg.enable_fake_agent {
            return Err(RpcError::invalid_params("Fake agent is not offered on this host"));
        }
        let profile = match p.profile_id.as_deref().filter(|id| *id != p.agent.as_str()) {
            None => None,
            Some(id) => Some(
                self.ctx
                    .store
                    .profile_get(id)
                    .map_err(|e| RpcError::internal(e.to_string()))?
                    .filter(|pr| pr.agent == p.agent)
                    .ok_or_else(|| RpcError::not_found("no such login"))?,
            ),
        };
        let profile_id = profile.as_ref().map(|p| p.profile_id.clone()).unwrap_or_else(|| p.agent.as_str().to_string());
        // One sign-in per login: whoever asks again joins the one that is waiting.
        let waiting = lock(&self.list)
            .iter()
            .find(|l| {
                let s = lock(&l.state);
                s.agent == p.agent && s.profile_id == profile_id && !s.state.finished()
            })
            .cloned();
        if let Some(l) = waiting {
            return page(&l).await;
        }
        let spec = agents::spec_for(p.agent, profile.as_ref(), cfg);
        let status = agents::status_for(p.agent, profile.as_ref(), cfg);
        let Some(recipe) = recipe(&spec, cfg).filter(|_| status.sign_in) else {
            return Err(RpcError::new(
                codes::UNAVAILABLE,
                match status.problem.filter(|_| !status.installed) {
                    Some(problem) => problem,
                    None => format!("{} can't be signed in from here yet. On the computer, run: {}", status.display_name, spec.login_fix),
                },
            ));
        };
        let login = self.spawn(&recipe, p.agent, profile_id, here)?;
        self.ctx.audit.log(
            "agent.login_start",
            json!({"login_id": login.get().login_id, "agent": p.agent, "profile_id": login.get().profile_id, "by": who, "pid": login.pid}),
        );
        page(&login).await
    }

    fn spawn(&self, recipe: &Recipe, agent: AgentKind, profile_id: String, here: bool) -> Result<Arc<Login>, RpcError> {
        let io = |e: std::io::Error| RpcError::internal(format!("could not start the sign-in: {e}"));
        // Wide, so the command never wraps the page's address itself.
        let (master, slave) = crate::terminal::open_pty(1000, 50).map_err(io)?;
        let stdio = || slave.try_clone().map(Stdio::from);
        let home = &self.ctx.cfg.home_dir;
        let mut cmd = Command::new(&recipe.program);
        cmd.args(&recipe.args)
            .current_dir(home)
            .stdin(stdio().map_err(io)?)
            .stdout(stdio().map_err(io)?)
            .stderr(stdio().map_err(io)?)
            .env("TERM", "xterm-256color")
            .env("HOME", home)
            .envs(recipe.env.iter().cloned());
        // The host's own settings are not the command's business.
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("AGENTHOST_") {
                cmd.env_remove(k);
            }
        }
        if !here {
            // You are not at the computer: don't open the page on its screen.
            let nothing = ["/usr/bin/true", "/bin/true"].into_iter().find(|p| Path::new(p).is_file()).unwrap_or("true");
            cmd.env("BROWSER", nothing);
        }
        // SAFETY: only async-signal-safe calls between fork and exec. Standard
        // input is already the terminal here: make it this new session's.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| RpcError::internal(format!("could not start {}: {e}", recipe.program.display())))?;
        drop(slave);
        drop(cmd);
        let master = File::from(master);
        let mut out = master.try_clone().map_err(io)?;
        let (wake, _) = watch::channel(0u64);
        let login = Arc::new(Login {
            pid: child.id() as i32,
            input: Mutex::new(master),
            state: Mutex::new(AgentLogin {
                login_id: new_id("login"),
                agent,
                profile_id,
                state: AgentLoginState::Starting,
                url: None,
                wants_code: false,
                answer: recipe.answer,
                message: None,
                started_at: now_ms(),
            }),
            code: Mutex::new(None),
            exited: AtomicBool::new(false),
            wake,
            ctx: self.ctx.clone(),
        });
        lock(&self.list).push(login.clone());

        // Output: look for the page's address, then the prompt for its code.
        let output = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (l, buf, prompt, fixed_page) = (login.clone(), output.clone(), recipe.code_prompt, recipe.page);
        std::thread::Builder::new()
            .name("login-read".into())
            .spawn(move || {
                let mut chunk = vec![0u8; 16 * 1024];
                loop {
                    let n = match out.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        // EIO: nothing holds the other side open any more.
                        Err(_) => break,
                    };
                    let text = {
                        let mut b = lock(&buf);
                        if b.len() < MAX_OUTPUT {
                            b.extend_from_slice(&chunk[..n]);
                        }
                        plain_text(&b)
                    };
                    let prompted = prompt.map(|p| squash(&text).contains(&squash(p)));
                    let url = fixed_page.map(str::to_string).or_else(|| find_url(&text));
                    if let (Some(url), Some(true) | None) = (url, prompted) {
                        l.set(|s| {
                            if s.state == AgentLoginState::Starting {
                                s.state = AgentLoginState::Waiting;
                                s.url = Some(url);
                                s.wants_code = prompted.is_some();
                            }
                        });
                    }
                }
            })
            .map_err(io)?;

        // The command's end decides how the sign-in went.
        let (l, list, audit) = (login.clone(), self.list.clone(), self.ctx.clone());
        std::thread::Builder::new()
            .name("login-wait".into())
            .spawn(move || {
                use std::os::unix::process::ExitStatusExt;
                let st = child.wait();
                l.exited.store(true, Ordering::SeqCst);
                // Let the reader take in the command's last words first.
                std::thread::sleep(Duration::from_millis(50));
                let ok = st.as_ref().map(|s| s.success()).unwrap_or(false);
                let status = match &st {
                    Ok(s) => match (s.code(), s.signal()) {
                        (Some(c), _) => format!("code {c}"),
                        (_, Some(sig)) => format!("signal {sig}"),
                        _ => "unknown".into(),
                    },
                    Err(e) => e.to_string(),
                };
                let text = plain_text(&lock(&output));
                let code = lock(&l.code).take();
                let end = l.set(|s| {
                    if ok {
                        s.state = AgentLoginState::Done;
                    } else {
                        s.state = AgentLoginState::Failed;
                        s.message = Some(failure_message(&text, prompt, code.as_deref(), &status));
                    }
                });
                audit.audit.log("agent.login_end", json!({"login_id": end.login_id, "agent": end.agent, "state": end.state, "exit": status}));
                lock(&list).retain(|x| !Arc::ptr_eq(x, &l));
            })
            .map_err(io)?;

        // Nobody finished it: stop waiting.
        let l = login.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(LOGIN_TIMEOUT_SECS)).await;
            if !l.exited.load(Ordering::SeqCst) {
                l.set(|s| {
                    s.state = AgentLoginState::Failed;
                    s.message = Some(format!("nobody finished the sign-in in {} minutes", LOGIN_TIMEOUT_SECS / 60));
                });
                l.stop();
            }
        });
        Ok(login)
    }

    /// `agent.login_code`: type the page's code into the waiting command.
    pub fn code(&self, p: AgentLoginCodeParams) -> Result<AgentLogin, RpcError> {
        let login = self.find(&p.login_id)?;
        let code = p.code.trim();
        if code.is_empty() || code.len() > MAX_LOGIN_CODE || code.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(RpcError::invalid_params(match login.get().answer {
                AgentLoginAnswer::ApiKey => "that is not an API key: copy the whole key from the dashboard",
                AgentLoginAnswer::Code => "that is not a sign-in code: copy the whole code from the page",
            }));
        }
        {
            let s = login.get();
            // Over, though still listed for the moment it takes to tidy up: the same answer
            // as once it is gone, not "not waiting for a code".
            if s.state.finished() {
                return Err(RpcError::not_found("that sign-in is over; start again"));
            }
            if s.state != AgentLoginState::Waiting || !s.wants_code {
                return Err(RpcError::invalid_state(match s.state {
                    AgentLoginState::Checking => "a code is already being checked",
                    _ => "this sign-in is not waiting for a code",
                }));
            }
        }
        *lock(&login.code) = Some(code.to_string());
        lock(&login.input)
            .write_all(format!("{code}\r").as_bytes())
            .map_err(|e| RpcError::internal(format!("could not hand the code over: {e}")))?;
        Ok(login.set(|s| s.state = AgentLoginState::Checking))
    }

    /// `agent.login_cancel`. A sign-in that is already over is fine.
    pub fn cancel(&self, id: &str) {
        if let Ok(login) = self.find(id) {
            login.set(|s| s.state = AgentLoginState::Cancelled);
            login.stop();
        }
    }

    /// Stop every sign-in (the host is stopping).
    pub fn close_all(&self) {
        let all: Vec<_> = lock(&self.list).clone();
        for l in all {
            l.set(|s| s.state = AgentLoginState::Cancelled);
            l.stop();
        }
    }
}

/// The sign-in once its page is known, or why there is none.
async fn page(login: &Arc<Login>) -> Result<AgentLogin, RpcError> {
    let mut rx = login.wake.subscribe();
    let wait = async {
        loop {
            let s = login.get();
            if s.state != AgentLoginState::Starting {
                return s;
            }
            if rx.changed().await.is_err() {
                return login.get();
            }
        }
    };
    let s = match tokio::time::timeout(PAGE_WAIT, wait).await {
        Ok(s) => s,
        Err(_) => {
            let s = login.set(|s| {
                s.state = AgentLoginState::Failed;
                s.message = Some("the sign-in command did not show a page to sign in on".into());
            });
            login.stop();
            s
        }
    };
    match s.state {
        AgentLoginState::Failed | AgentLoginState::Cancelled => Err(RpcError::new(
            codes::UNAVAILABLE,
            s.message.unwrap_or_else(|| "the sign-in was cancelled".into()),
        )),
        _ => Ok(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_page_from_what_claude_prints() {
        // As `claude auth login` 2.1 prints it: the address is a terminal link.
        let raw = b"Opening browser to sign in\xe2\x80\xa6\r\nIf the browser didn't open, visit: \x1b]8;;https://claude.com/cai/oauth/authorize?code=true&state=abc\x07https://claude.com/cai/oauth/authorize?code=true&state=abc\x1b]8;;\x07\r\nPaste code here if prompted > ";
        let text = plain_text(raw);
        assert_eq!(find_url(&text).as_deref(), Some("https://claude.com/cai/oauth/authorize?code=true&state=abc"));
        assert!(text.contains("Paste code here"));
        // Colours and cursor moves go too.
        assert_eq!(plain_text(b"\x1b[1;32mok\x1b[0m\x1b[?25h"), "ok");
    }

    #[test]
    fn an_address_still_arriving_is_not_a_page() {
        assert_eq!(find_url("visit: https://claude.com/cai/oauth/auth"), None);
        assert_eq!(find_url("visit: https://"), None);
        assert_eq!(find_url("nothing here\n"), None);
    }

    #[test]
    fn a_failure_is_told_in_the_command_s_words() {
        let text = "visit: https://x.example/a\r\nPaste code here if prompted > abc#def\r\nLogin failed: That code wasn't accepted.\r\n";
        assert_eq!(failure_message(text, Some("Paste code here"), Some("abc#def"), "code 1"), "That code wasn't accepted.");
        // As Claude Code prints it: on the prompt's own line, the code not echoed.
        let text = "Paste code here if prompted > Login failed: That code wasn't accepted. Sign in again to get a new code.\r\n";
        assert_eq!(failure_message(text, Some("Paste code here"), Some("abc#def"), "code 1"), "That code wasn't accepted. Sign in again to get a new code.");
        assert_eq!(failure_message("", None, None, "signal 9"), "the sign-in command ended (signal 9)");
        // The code never ends up in the message, even as the last thing printed.
        assert_eq!(failure_message("Paste code here > s3cret\r\n", Some("Paste code here"), Some("s3cret"), "code 1"), "the sign-in command ended (code 1)");
    }

    #[test]
    fn reads_opencode_s_drawn_prompt_and_failures() {
        // OpenCode moves the cursor where a space goes, and frames its lines.
        let raw = b"\xe2\x97\x86  API\x1b[1Ckey\x1b[1C(service\x1b[1Caccount)\r\n";
        assert!(plain_text(raw).contains("API key (service account)"));
        assert!(squash(&plain_text(raw)).contains(&squash("API key")));
        let text = "\u{25c6}  API key (service account)\r\n\u{25aa}\u{25aa}\u{25aa}\r\n\u{25a0}  Unauthorized\r\n\u{2502}\r\n\u{2514}  Failed\r\n";
        assert_eq!(failure_message(text, Some("API key"), Some("sk-x"), "code 1"), "Unauthorized");
    }
}
