//! The browser: a headless Chromium per workspace, which agents drive with
//! the gateway's `agenthost__browser_*` tools and you watch and use in the
//! desktop's right panel (see `agenthost_proto::browser`).
//!
//! - Each workspace has its own profile under `<data>/browser/<workspace>`,
//!   so a sign-in there lasts and every session of that workspace shares it.
//! - The host talks to it over `--remote-debugging-pipe`: no port is open.
//! - Its traffic goes through an egress proxy of its own that allows what
//!   the workspace's network settings allow, and nothing on this computer.
//! - It only opens web addresses, never downloads, and runs with Chromium's
//!   own sandbox (it is the host's child, outside the agents' sandbox).
//! - It starts when a tab is wanted and stops after [`IDLE_STOP`] with
//!   nobody watching and no agent using it. The profile stays.

mod agent;
mod cdp;
pub mod keys;
pub mod record;
pub mod snapshot;

pub use agent::AgentOut;

use crate::bus::BusMsg;
use crate::ctx::Ctx;
use crate::proxy::{EgressProxy, ProxyHooks};
use agenthost_proto::jsonrpc::{codes, RpcError};
use agenthost_proto::*;
use anyhow::{anyhow, Context, Result};
use cdp::{Cdp, CdpEvent, Pipes};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch, Notify};

/// A browser nobody watched or used for this long is stopped.
pub const IDLE_STOP: Duration = Duration::from_secs(3 * 60);
/// A browser with no open tabs left is stopped after this grace period.
pub const EMPTY_STOP: Duration = Duration::from_secs(30);
/// Maximum concurrent headless workspace browsers kept alive at once; when another
/// workspace needs a browser, the least-recently-used unwatched instance is stopped
/// cleanly (its cookies and sign-ins stay on disk in its profile directory).
pub const MAX_CONCURRENT_BROWSERS: usize = 2;
/// Lines of the browser's stderr kept to explain a failed start.
const STDERR_KEPT: usize = 30;
/// Messages kept per tab for `browser_console`.
const LOG_KEPT: usize = 200;
/// The largest picture side sent to a viewer.
/// The longest side of a picture, in pixels (the desktop decodes up to this).
const MAX_FRAME_SIDE: u32 = 8192;
/// JPEG quality of the panel's pictures while the page moves: they only cross a local socket.
const FRAME_QUALITY: u32 = 92;
/// Frames closer together than this are the page moving (a scroll, a video, an animation).
const MOVING_GAP: Duration = Duration::from_millis(120);
/// This many such frames in a row and the pictures become JPEG, which keeps up with movement;
/// a caret blinking or a clock ticking never gets there, and stays exact.
const MOVING_FRAMES: u8 = 2;
/// A page that has not changed for this long is still: its pictures become PNG again, every
/// pixel as the browser drew it (JPEG smears the edges of small coloured text).
const STILL_AFTER: Duration = Duration::from_millis(300);
/// What agents and the panel are told while the browser is open as a window.
pub const WINDOW_OPEN: &str = "this workspace's browser is open in a window of its own on the computer (the user is signing in there); it can be used here again once that window is closed";
/// How long a page that can't be screencast yet is asked again (see `Instance::start_cast`).
const CAST_TRIES: u32 = 40;
/// How long a viewer waits for the browser before it is given what there is.
const CAST_PATIENCE: Duration = Duration::from_secs(3);
const CAST_RETRY: Duration = Duration::from_millis(150);

/// The host's script in every page, kept in a world of its own that the page's scripts
/// can't see: the pointer's look, the site's icon, and a menu for `<select>` boxes.
const PAGE_JS: &str = include_str!("page.js");
const PAGE_WORLD: &str = "agenthost";
/// CDP binding name exposed only inside [`PAGE_WORLD`] so the host learns when a page calls
/// WebAuthn (`navigator.credentials.get/create` with `publicKey`) in headless Chromium.
const PASSKEY_BINDING: &str = "__agenthostPasskey";
/// How long a page gets to hand over its icon.
const FAVICON_WAIT: Duration = Duration::from_secs(8);

/// Main-world shim that notices active WebAuthn / passkey calls (not `mediation: "conditional"`
/// autofill probes) and pings [`PAGE_WORLD`] over a per-instance random DOM event. The page's
/// own call still runs untouched and no global property is added to `window`.
fn passkey_hook_js(event_name: &str) -> String {
    format!(
        r#"(() => {{
  const C = globalThis.CredentialsContainer && globalThis.CredentialsContainer.prototype;
  if (!C) return;
  const notify = () => {{ try {{ document.dispatchEvent(new Event('{event_name}')); }} catch (_) {{}} }};
  for (const k of ['get', 'create']) {{
    const orig = C[k];
    if (typeof orig !== 'function') continue;
    const wrapped = function (options) {{
      try {{
        if (options && typeof options === 'object' && options.publicKey && options.mediation !== 'conditional') {{
          notify();
        }}
      }} catch (_) {{}}
      return orig.apply(this, arguments);
    }};
    try {{
      Object.defineProperty(wrapped, 'name', {{ value: k, configurable: true }});
      Object.defineProperty(wrapped, 'length', {{ value: orig.length, configurable: true }});
      Object.defineProperty(C, k, {{ value: wrapped, writable: true, enumerable: true, configurable: true }});
    }} catch (_) {{}}
  }}
}})();"#
    )
}

/// Isolated-world listener ([`PAGE_WORLD`]) that forwards the per-instance passkey event to
/// Chromium's `Runtime.bindingCalled` notification via [`PASSKEY_BINDING`].
fn passkey_bridge_js(event_name: &str) -> String {
    format!(
        r#"(() => {{
  if (globalThis.__agenthostPasskeyBridge) return;
  globalThis.__agenthostPasskeyBridge = true;
  document.addEventListener('{event_name}', () => {{
    try {{
      if (typeof globalThis.{PASSKEY_BINDING} === 'function') globalThis.{PASSKEY_BINDING}('1');
    }} catch (_) {{}}
  }});
}})();"#
    )
}

/// Linux browsers that speak the DevTools protocol, by command name.
const LINUX_BROWSERS: &[&str] = &["chromium", "chromium-browser", "google-chrome-stable", "google-chrome", "brave-browser", "brave", "microsoft-edge-stable"];
/// The same on macOS, by app bundle.
const MAC_BROWSERS: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file()))
}

/// The browser this host runs: `$AGENTHOST_BROWSER`, else the first
/// Chromium-based browser installed.
pub fn find_browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AGENTHOST_BROWSER").map(PathBuf::from) {
        return p.is_file().then_some(p);
    }
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        for app in MAC_BROWSERS {
            let p = PathBuf::from(app);
            if p.is_file() {
                return Some(p);
            }
            if let Some(h) = &home {
                let mine = h.join(app.trim_start_matches('/'));
                if mine.is_file() {
                    return Some(mine);
                }
            }
        }
        return None;
    }
    LINUX_BROWSERS.iter().find_map(|b| which(b))
}

/// How Chromium is started for a workspace: headless, driven over the pipe,
/// through `proxy_port`, and quiet (no sync, updates or pings of its own).
pub fn browser_args(profile: &Path, proxy_port: u16) -> Vec<String> {
    let (w, h) = BROWSER_DEFAULT_SIZE;
    let mut a: Vec<String> = [
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        // Pages can't tell an agent drives it (sign-in pages refuse automated browsers).
        "--disable-blink-features=AutomationControlled",
        // Everything, localhost included, goes through the workspace's proxy.
        "--proxy-bypass-list=<-loopback>",
        // WebRTC would otherwise send UDP around the proxy.
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--disable-quic",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--disable-domain-reliability",
        "--disable-default-apps",
        "--disable-extensions",
        "--disable-features=Translate,MediaRouter,OptimizationHints,AutofillServerCommunication,InterestFeedContentSuggestions,BackForwardCache",
        "--no-pings",
        "--metrics-recording-only",
        "--mute-audio",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(format!("--user-data-dir={}", profile.display()));
    a.push(format!("--proxy-server=http://127.0.0.1:{proxy_port}"));
    a.push(format!("--window-size={w},{h}"));
    // Sign-ins are kept by the profile alone, not your keyring (which a
    // service may not reach, and which would ask on macOS).
    a.push(if cfg!(target_os = "macos") { "--use-mock-keychain".into() } else { "--password-store=basic".into() });
    a.push("about:blank".into());
    a
}

fn clamp_size(w: Option<u32>, h: Option<u32>) -> (u32, u32) {
    let (dw, dh) = BROWSER_DEFAULT_SIZE;
    (w.unwrap_or(dw).clamp(BROWSER_MIN_SIZE, BROWSER_MAX_SIZE), h.unwrap_or(dh).clamp(BROWSER_MIN_SIZE, BROWSER_MAX_SIZE))
}

// ---------------------------------------------------------------------------
// Viewers: the frames one connection gets of one tab
// ---------------------------------------------------------------------------

struct Frame {
    data: Arc<str>,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct ViewerInner {
    /// The newest frame not yet sent; a newer one replaces it.
    latest: Mutex<Option<Arc<Frame>>>,
    sent: AtomicU64,
    acked: AtomicU64,
    wake: Notify,
    gone: AtomicBool,
}

impl ViewerInner {
    fn offer(&self, f: Arc<Frame>) {
        *self.latest.lock().unwrap() = Some(f);
        self.wake.notify_one();
    }
}

/// One connection watching one tab. Dropping it stops the frames.
pub struct Attachment {
    pub tab_id: String,
    pub workspace_id: String,
    inner: Arc<ViewerInner>,
    browsers: Weak<Browsers>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Attachment {
    /// Start sending frames with `send`, which says whether the client is
    /// still there.
    pub fn start<F, Fut>(&mut self, send: F)
    where
        F: Fn(BrowserFrame) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = bool> + Send,
    {
        let inner = self.inner.clone();
        let tab_id = self.tab_id.clone();
        self.task = Some(tokio::spawn(async move {
            loop {
                if inner.gone.load(Ordering::Relaxed) {
                    return;
                }
                let ahead = inner.sent.load(Ordering::Relaxed).saturating_sub(inner.acked.load(Ordering::Relaxed));
                let next = if ahead < BROWSER_FRAMES_AHEAD { inner.latest.lock().unwrap().take() } else { None };
                match next {
                    Some(f) => {
                        let frame_id = inner.sent.fetch_add(1, Ordering::Relaxed) + 1;
                        let frame = BrowserFrame { tab_id: tab_id.clone(), frame_id, data: f.data.to_string(), page_width: f.width, page_height: f.height };
                        if !send(frame).await {
                            return;
                        }
                    }
                    None => inner.wake.notified().await,
                }
            }
        }));
    }

    pub fn ack(&self, frame_id: u64) {
        self.inner.acked.fetch_max(frame_id.min(self.inner.sent.load(Ordering::Relaxed)), Ordering::Relaxed);
        self.inner.wake.notify_one();
        if let Some(b) = self.browsers.upgrade() {
            b.touch_tab(&self.tab_id);
        }
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.inner.gone.store(true, Ordering::Relaxed);
        self.inner.wake.notify_one();
        if let Some(t) = self.task.take() {
            t.abort();
        }
        if let Some(b) = self.browsers.upgrade() {
            b.viewer_left(&self.tab_id);
        }
    }
}

// ---------------------------------------------------------------------------
// One workspace's browser
// ---------------------------------------------------------------------------

struct Tab {
    id: String,
    /// The flat CDP session attached to it.
    cdp: String,
    url: String,
    title: String,
    loading: bool,
    session_id: Option<String>,
    width: u32,
    height: u32,
    /// Picture pixels per CSS pixel.
    scale: f32,
    back: bool,
    forward: bool,
    used: Instant,
    viewers: Vec<Arc<ViewerInner>>,
    last_frame: Option<Arc<Frame>>,
    casting: bool,
    /// The page is moving, so its pictures are JPEG ([`MOVING_FRAMES`]); PNG otherwise.
    moving: bool,
    /// When the last picture came, and how many in a row came quickly.
    frame_at: Option<Instant>,
    quick: u8,
    /// Something is waiting for the page to be still, to go back to PNG.
    calming: bool,
    /// The tab whose page opened this one.
    opener: Option<String>,
    favicon: Option<String>,
    cursor: Option<String>,
    dialog: Option<BrowserDialog>,
    /// Counts active passkey / WebAuthn requests on the current page (resets on navigation).
    passkey_prompt: u64,
    /// The host's own script world in the page ([`PAGE_JS`]), while the page lasts.
    world: Option<i64>,
    /// Where the pointer last was, and whether something is asking the page what it
    /// should look like there.
    pointer: (f32, f32),
    probing: bool,
    /// A session's recording of this tab ([`record`]): it gets every frame.
    rec: Option<Arc<record::Sink>>,
    /// The button held down, so moves while it is drag.
    pressed: Option<BrowserButton>,
    log: VecDeque<(u64, String)>,
    log_seq: u64,
    /// What the agent has read of `log`.
    log_read: u64,
    /// Counts finished loads, so an agent can wait for the next.
    loads: watch::Sender<u64>,
}

impl Tab {
    fn describe(&self) -> BrowserTab {
        BrowserTab {
            tab_id: self.id.clone(),
            url: self.url.clone(),
            title: self.title.clone(),
            loading: self.loading,
            session_id: self.session_id.clone(),
            width: self.width,
            height: self.height,
            scale: self.scale,
            can_go_back: self.back,
            can_go_forward: self.forward,
            opener_id: self.opener.clone(),
            favicon: self.favicon.clone(),
            cursor: self.cursor.clone(),
            dialog: self.dialog.clone(),
            passkey_prompt: self.passkey_prompt,
        }
    }

    /// What to ask the screencast for now: JPEG while the page moves or is being recorded
    /// (a recording is made of JPEG frames), exact PNG otherwise.
    fn cast_params(&self) -> Value {
        screencast_params(self.width, self.height, self.scale, self.moving || self.rec.is_some())
    }

    fn note(&mut self, line: String) {
        self.log_seq += 1;
        self.log.push_back((self.log_seq, line));
        while self.log.len() > LOG_KEPT {
            self.log.pop_front();
        }
    }
}

#[derive(Default)]
struct State {
    tabs: Vec<Tab>,
    blocked: VecDeque<String>,
}

pub struct Instance {
    workspace_id: String,
    cdp: Cdp,
    child: Mutex<Option<tokio::process::Child>>,
    _proxy: EgressProxy,
    st: Mutex<State>,
    user_agent: String,
    /// Per-instance random DOM event name bridging main-world WebAuthn calls to [`PAGE_WORLD`].
    passkey_event: String,
    used: Mutex<Instant>,
    alive: AtomicBool,
    /// Set when we asked it to quit, so its exit is no surprise.
    stopping: AtomicBool,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

impl Instance {
    fn touch(&self) {
        *self.used.lock().unwrap() = Instant::now();
    }

    fn info(&self) -> BrowserInfo {
        let st = self.st.lock().unwrap();
        BrowserInfo {
            workspace_id: self.workspace_id.clone(),
            running: self.alive.load(Ordering::Relaxed),
            tabs: st.tabs.iter().map(Tab::describe).collect(),
            blocked: st.blocked.iter().cloned().collect(),
            window: false,
            error: None,
        }
    }

    fn tab_session(&self, tab_id: &str) -> Option<String> {
        self.st.lock().unwrap().tabs.iter().find(|t| t.id == tab_id).map(|t| t.cdp.clone())
    }

    fn describe_tab(&self, tab_id: &str) -> Option<BrowserTab> {
        self.st.lock().unwrap().tabs.iter().find(|t| t.id == tab_id).map(Tab::describe)
    }

    async fn call(&self, tab_id: &str, method: &str, params: Value) -> Result<Value> {
        let s = self.tab_session(tab_id).ok_or_else(|| anyhow!("the tab is closed"))?;
        self.cdp.call(method, params, Some(&s)).await
    }

    /// Start (or start again) a tab's screencast. Asked of Chromium every time, whatever
    /// we believe is running: `casting` is set only once Chromium agreed. A page in the
    /// middle of a navigation (a refused site turning into its error page, say) answers
    /// "Not attached to an active page" for a moment, so this tries again for a while.
    async fn start_cast(&self, tab_id: &str) -> Result<()> {
        let mut tries = 0;
        loop {
            let params = {
                let st = self.st.lock().unwrap();
                st.tabs.iter().find(|t| t.id == tab_id).ok_or_else(|| anyhow!("the tab is closed"))?.cast_params()
            };
            // Chromium refuses a start while a screencast runs ("Screencast is already
            // active"), whatever it is asked for: stop first, running or not.
            if let Some(s) = self.tab_session(tab_id) {
                self.cdp.send("Page.stopScreencast", json!({}), Some(&s));
            }
            match self.call(tab_id, "Page.startScreencast", params).await {
                Ok(_) => {
                    if let Some(t) = self.st.lock().unwrap().tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.casting = true;
                    }
                    return Ok(());
                }
                Err(e) if tries >= CAST_TRIES => return Err(e),
                Err(e) => {
                    tracing::debug!("browser: screencast of {tab_id} not started yet: {e:#}");
                    tries += 1;
                    tokio::time::sleep(CAST_RETRY).await;
                }
            }
        }
    }

    /// Run `expression` in the host's own world of a tab's page, with [`PAGE_JS`] there
    /// (`__agenthost`). The world is found once per page and again after a navigation.
    async fn in_world(&self, tab_id: &str, expression: &str, wait: bool) -> Result<Value> {
        for _ in 0..2 {
            let known = self.st.lock().unwrap().tabs.iter().find(|t| t.id == tab_id).ok_or_else(|| anyhow!("the tab is closed"))?.world;
            let ctx = match known {
                Some(c) => c,
                None => {
                    let r = self.call(tab_id, "Page.createIsolatedWorld", json!({"frameId": tab_id, "worldName": PAGE_WORLD})).await?;
                    let c = r["executionContextId"].as_i64().ok_or_else(|| anyhow!("no world"))?;
                    if let Some(t) = self.st.lock().unwrap().tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.world = Some(c);
                    }
                    c
                }
            };
            let source = format!("{PAGE_JS}\n;{expression}");
            match self.call(tab_id, "Runtime.evaluate", json!({"expression": source, "contextId": ctx, "returnByValue": true, "awaitPromise": wait})).await {
                Ok(r) if r.get("exceptionDetails").is_none() => return Ok(r["result"]["value"].clone()),
                Ok(r) => return Err(anyhow!("{}", r["exceptionDetails"]["text"].as_str().unwrap_or("the page's script failed"))),
                // The page moved on and took the world with it: find the new one.
                Err(e) if known.is_none() => return Err(e),
                Err(_) => {
                    if let Some(t) = self.st.lock().unwrap().tabs.iter_mut().find(|t| t.id == tab_id) {
                        t.world = None;
                    }
                }
            }
        }
        Err(anyhow!("the page keeps changing"))
    }

    fn stderr_tail(&self) -> String {
        let e = self.stderr.lock().unwrap();
        e.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default()
    }
}

/// Whether a refused `host:port` is one to ask about: the workspace's network rules don't
/// include it, and including it could let the browser reach it. Not this computer or the
/// local network (refused whatever the rules say), and not a site the rules already include
/// (refused for where it resolves, or for not resolving).
pub(crate) fn askable(network: &NetworkProfile, host: &str, port: u16) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".localhost") {
        return false;
    }
    if h.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok_and(crate::proxy::ip_is_denied) {
        return false;
    }
    !crate::proxy::host_allowed(&crate::sandbox::profile_hosts(network), &h, port)
}

/// A refused site as it is listed (`name`, or `name:port` off the web's own ports).
fn listed(host: &str, port: u16) -> String {
    if port == 443 || port == 80 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

/// [`listed`] read back: the name and a port.
fn unlisted(entry: &str) -> (&str, u16) {
    match entry.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') => port.parse().map_or((entry, 443), |p| (name, p)),
        _ => (entry, 443),
    }
}

/// The browser's network: what its workspace allows, nothing else.
struct BrowserNet {
    ctx: Arc<Ctx>,
    workspace_id: String,
    browsers: Weak<Browsers>,
    /// The browser as a window on screen ([`Browsers::open_window`]): it also reaches
    /// [`PASSKEY_TUNNEL_HOSTS`].
    window: bool,
}

/// Where a browser and a phone meet when you sign in with a passkey on the phone (the QR
/// code): the phone's maker runs a relay both connect to, carrying data only the two can
/// read. These are the two built into Chromium, Google's (Android) and Apple's (iPhone).
/// The browser's window may reach them whatever the workspace's rules say, because without
/// them the prompt it was opened for waits for ever; they don't join the rules, so agents
/// and the headless browser reach them no more than before.
pub const PASSKEY_TUNNEL_HOSTS: &[&str] = &["cable.ua5v.com", "cable.auth.com"];

/// What a browser may reach: its workspace's hosts, and for a window the passkey relays.
fn browser_hosts(mut workspace: Vec<String>, window: bool) -> Vec<String> {
    if window {
        workspace.extend(PASSKEY_TUNNEL_HOSTS.iter().map(|h| h.to_string()));
    }
    workspace
}

impl ProxyHooks for BrowserNet {
    fn allowed_hosts(&self) -> Vec<String> {
        match self.ctx.store.workspace_get(&self.workspace_id) {
            Ok(Some(ws)) => browser_hosts(crate::sandbox::profile_hosts(&ws.network), self.window),
            _ => vec![],
        }
    }
    fn on_denied(&self, host: &str, port: u16, reason: &str) {
        if let Some(b) = self.browsers.upgrade() {
            b.blocked(&self.workspace_id, host, port, reason);
        }
    }
    fn gateway_socket(&self) -> Option<PathBuf> {
        None
    }
    /// Local pages it may show: the workspace's folder and its sessions' own folders,
    /// which is what an agent of the workspace can read anyway.
    fn file_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![];
        if let Ok(Some(ws)) = self.ctx.store.workspace_get(&self.workspace_id) {
            roots.push(PathBuf::from(ws.path));
        }
        if let Ok(sessions) = self.ctx.store.session_list(Some(&self.workspace_id)) {
            roots.extend(sessions.into_iter().filter_map(|s| s.worktree).map(|w| PathBuf::from(w.path)));
        }
        roots
    }
}

// ---------------------------------------------------------------------------
// All of them
// ---------------------------------------------------------------------------

pub struct Browsers {
    ctx: Arc<Ctx>,
    me: Weak<Browsers>,
    running: Mutex<HashMap<String, Arc<Instance>>>,
    /// One start at a time, so two callers don't launch on one profile.
    starting: tokio::sync::Mutex<()>,
    errors: Mutex<HashMap<String, String>>,
    /// The tab each agent session works in.
    session_tabs: Mutex<HashMap<String, String>>,
    /// Recordings in progress, by session.
    recordings: Mutex<HashMap<String, Recording>>,
    /// Workspaces whose browser is open as a window on screen ([`Browsers::open_window`]).
    windows: Mutex<HashMap<String, Arc<Window>>>,
}

/// A workspace's browser open as an ordinary window, for what only the browser itself can
/// ask (a passkey). Nothing drives it: it is yours until you close it.
struct Window {
    pid: u32,
    /// Sites it was refused that a rule could allow, newest first.
    blocked: Mutex<VecDeque<String>>,
    _proxy: EgressProxy,
}

impl Window {
    /// Ask it to quit as closing its window would, so it saves its cookies.
    fn close(&self) {
        // SAFETY: a signal to a process this host started and still waits on, so the id
        // is not another's.
        unsafe {
            libc::kill(self.pid as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// How Chromium is started as a window: the workspace's profile and proxy as in
/// [`browser_args`], and otherwise as plain as can be, so its own prompts work.
pub fn window_args(profile: &Path, proxy_port: u16, url: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["--no-first-run", "--no-default-browser-check", "--proxy-bypass-list=<-loopback>", "--force-webrtc-ip-handling-policy=disable_non_proxied_udp", "--disable-quic", "--ozone-platform-hint=auto", "--new-window"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    a.push(format!("--user-data-dir={}", profile.display()));
    a.push(format!("--proxy-server=http://127.0.0.1:{proxy_port}"));
    // As in `browser_args`: the same store, or the cookies of one could not be read by the other.
    a.push(if cfg!(target_os = "macos") { "--use-mock-keychain".into() } else { "--password-store=basic".into() });
    a.push(url.unwrap_or("about:blank").to_string());
    a
}

/// What of a `browser.window`'s environment is passed on: the names in
/// [`BROWSER_WINDOW_ENV`], with values a path or an address could be.
pub fn window_env(env: &std::collections::BTreeMap<String, String>) -> Vec<(String, String)> {
    env.iter().filter(|(k, v)| BROWSER_WINDOW_ENV.contains(&k.as_str()) && !v.is_empty() && v.len() <= 1024 && !v.contains(['\0', '\n'])).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// A session's recording and the tab it records.
struct Recording {
    recorder: record::Recorder,
    workspace_id: String,
    tab_id: String,
}

fn rpc(e: anyhow::Error) -> RpcError {
    RpcError::new(codes::UNAVAILABLE, format!("{e:#}"))
}

impl Browsers {
    pub fn new(ctx: Arc<Ctx>) -> Arc<Browsers> {
        Arc::new_cyclic(|me| Browsers {
            ctx,
            me: me.clone(),
            running: Mutex::default(),
            starting: tokio::sync::Mutex::new(()),
            errors: Mutex::default(),
            session_tabs: Mutex::default(),
            recordings: Mutex::default(),
            windows: Mutex::default(),
        })
    }

    pub fn support(&self) -> BrowserSupport {
        match find_browser() {
            Some(p) => BrowserSupport { available: true, detail: p.display().to_string() },
            None => BrowserSupport {
                available: false,
                detail: if cfg!(target_os = "macos") {
                    "No Chromium-based browser found. Install Google Chrome or Chromium.".into()
                } else {
                    "No Chromium-based browser found. Install chromium (or Google Chrome).".into()
                },
            },
        }
    }

    pub fn profile_dir(&self, workspace_id: &str) -> PathBuf {
        self.ctx.cfg.data_dir.join("browser").join(workspace_id)
    }

    fn instance(&self, workspace_id: &str) -> Option<Arc<Instance>> {
        self.running.lock().unwrap().get(workspace_id).filter(|i| i.alive.load(Ordering::Relaxed)).cloned()
    }

    fn window(&self, workspace_id: &str) -> Option<Arc<Window>> {
        self.windows.lock().unwrap().get(workspace_id).cloned()
    }

    fn by_tab(&self, tab_id: &str) -> Result<Arc<Instance>, RpcError> {
        let running = self.running.lock().unwrap();
        running
            .values()
            .find(|i| i.st.lock().unwrap().tabs.iter().any(|t| t.id == tab_id))
            .cloned()
            .ok_or_else(|| RpcError::not_found("no such tab"))
    }

    fn info_for(&self, workspace_id: &str) -> BrowserInfo {
        let mut info = match self.instance(workspace_id) {
            Some(i) => i.info(),
            None => BrowserInfo { workspace_id: workspace_id.into(), running: false, tabs: vec![], blocked: vec![], window: false, error: None },
        };
        if let Some(w) = self.window(workspace_id) {
            info.window = true;
            info.blocked = w.blocked.lock().unwrap().iter().cloned().collect();
        }
        info.error = self.errors.lock().unwrap().get(workspace_id).cloned();
        // What the rules have come to include since is no longer refused by them.
        if !info.blocked.is_empty() {
            if let Ok(Some(ws)) = self.ctx.store.workspace_get(workspace_id) {
                info.blocked.retain(|e| {
                    let (host, port) = unlisted(e);
                    askable(&ws.network, host, port)
                });
            }
        }
        info
    }

    fn publish(&self, workspace_id: &str) {
        self.ctx.bus.publish(BusMsg::BrowserChanged(BrowserChanged { browser: self.info_for(workspace_id) }));
    }

    pub fn list(&self) -> BrowserList {
        let mut ids: Vec<String> = self.running.lock().unwrap().keys().cloned().collect();
        let more: Vec<String> = self.errors.lock().unwrap().keys().chain(self.windows.lock().unwrap().keys()).cloned().collect();
        for id in more {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids.sort();
        BrowserList { support: self.support(), browsers: ids.iter().map(|id| self.info_for(id)).collect() }
    }

    /// A viewer of a tab went: with nobody left to see it and no recording, its screencast
    /// stops now (a page at rest sends no frame that would show nobody is watching).
    fn viewer_left(&self, tab_id: &str) {
        let Ok(inst) = self.by_tab(tab_id) else { return };
        let mut st = inst.st.lock().unwrap();
        let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        t.viewers.retain(|v| !v.gone.load(Ordering::Relaxed));
        if t.viewers.is_empty() && t.rec.is_none() && t.casting {
            t.casting = false;
            inst.cdp.send("Page.stopScreencast", json!({}), Some(&t.cdp));
        }
    }

    fn touch_tab(&self, tab_id: &str) {
        if let Ok(i) = self.by_tab(tab_id) {
            i.touch();
        }
    }

    fn blocked(&self, workspace_id: &str, host: &str, port: u16, reason: &str) {
        let shown = listed(host, port);
        // Listed for the app to ask about only if allowing it could help; the page's log
        // has every refusal.
        let ask = match self.ctx.store.workspace_get(workspace_id) {
            Ok(Some(ws)) => askable(&ws.network, host, port),
            _ => false,
        };
        // Its window on screen is asked about in the app just the same.
        if let Some(w) = self.window(workspace_id) {
            let changed = {
                let mut b = w.blocked.lock().unwrap();
                if !ask || b.front() == Some(&shown) {
                    false
                } else {
                    b.retain(|h| *h != shown);
                    b.push_front(shown);
                    b.truncate(BROWSER_BLOCKED_KEPT);
                    true
                }
            };
            if changed {
                self.publish(workspace_id);
            }
            return;
        }
        let Some(inst) = self.instance(workspace_id) else { return };
        let changed = {
            let mut st = inst.st.lock().unwrap();
            for t in st.tabs.iter_mut() {
                t.note(format!("[network] {shown} was refused: {reason}"));
            }
            if !ask || st.blocked.front() == Some(&shown) {
                false
            } else {
                st.blocked.retain(|h| *h != shown);
                st.blocked.push_front(shown);
                st.blocked.truncate(BROWSER_BLOCKED_KEPT);
                true
            }
        };
        if changed {
            self.publish(workspace_id);
        }
    }

    /// The workspace's browser, started if need be.
    async fn ensure(&self, workspace_id: &str) -> Result<Arc<Instance>, RpcError> {
        if let Some(i) = self.instance(workspace_id) {
            return Ok(i);
        }
        let _g = self.starting.lock().await;
        if let Some(i) = self.instance(workspace_id) {
            return Ok(i);
        }
        if self.window(workspace_id).is_some() {
            return Err(RpcError::new(codes::UNAVAILABLE, WINDOW_OPEN));
        }
        if self.ctx.store.workspace_get(workspace_id).map_err(|e| RpcError::internal(e.to_string()))?.is_none() {
            return Err(RpcError::not_found("no such workspace"));
        }
        self.evict_for_capacity(workspace_id).await;
        match self.launch(workspace_id).await {
            Ok(i) => {
                self.errors.lock().unwrap().remove(workspace_id);
                self.running.lock().unwrap().insert(workspace_id.to_string(), i.clone());
                self.ctx.audit.log("browser.start", json!({"workspace_id": workspace_id}));
                self.publish(workspace_id);
                Ok(i)
            }
            Err(e) => {
                let msg = format!("{e:#}");
                tracing::warn!(workspace_id, "browser did not start: {msg}");
                self.errors.lock().unwrap().insert(workspace_id.to_string(), format!("The browser did not start: {msg}"));
                self.publish(workspace_id);
                Err(RpcError::new(codes::UNAVAILABLE, format!("the browser did not start: {msg}")))
            }
        }
    }

    async fn launch(&self, workspace_id: &str) -> Result<Arc<Instance>> {
        let bin = find_browser().ok_or_else(|| anyhow!("{}", self.support().detail))?;
        let profile = self.profile_dir(workspace_id);
        crate::config::create_private_dir(&profile).context("browser profile folder")?;
        let proxy = EgressProxy::start(Arc::new(BrowserNet { ctx: self.ctx.clone(), workspace_id: workspace_id.into(), browsers: self.me.clone(), window: false })).await?;
        let pipes = Pipes::new()?;
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(browser_args(&profile, proxy.http_port))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            // No display: it draws nothing on screen.
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY");
        let (ci, co) = (pipes.child_in.as_raw_fd(), pipes.child_out.as_raw_fd());
        // A memory group of its own: a browser that eats the memory goes alone.
        let group = crate::cgroups::shared(&format!("browser_{workspace_id}"));
        // SAFETY: only async-signal-safe calls (dup2, prctl, open, write) between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                Pipes::install_in_child(ci, co)?;
                if let Some(g) = &group {
                    g.join();
                }
                // It goes when the host does, even if the host is killed.
                #[cfg(target_os = "linux")]
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let mut child = cmd.spawn().with_context(|| format!("could not run {}", bin.display()))?;
        let stderr: Arc<Mutex<VecDeque<String>>> = Arc::default();
        if let Some(err) = child.stderr.take() {
            let keep = stderr.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut lines = tokio::io::BufReader::new(err).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let mut k = keep.lock().unwrap();
                    k.push_back(l);
                    while k.len() > STDERR_KEPT {
                        k.pop_front();
                    }
                }
            });
        }
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (closed_tx, closed_rx) = oneshot::channel();
        let cdp = pipes.connect(ev_tx, closed_tx);
        let version = match cdp.call_within("Browser.getVersion", json!({}), None, Duration::from_secs(20)).await {
            Ok(v) => v,
            Err(e) => {
                let _ = child.start_kill();
                tokio::time::sleep(Duration::from_millis(200)).await;
                let tail = stderr.lock().unwrap().iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
                return Err(anyhow!("{e:#}{}", if tail.is_empty() { String::new() } else { format!(" ({tail})") }));
            }
        };
        // Headless Chromium says so in its user agent; sites then refuse to sign you in.
        let user_agent = version["userAgent"].as_str().unwrap_or_default().replace("HeadlessChrome", "Chrome");
        let inst = Arc::new(Instance {
            workspace_id: workspace_id.to_string(),
            cdp,
            child: Mutex::new(Some(child)),
            _proxy: proxy,
            st: Mutex::default(),
            user_agent,
            passkey_event: format!("__ah_pk_{}", uuid::Uuid::new_v4().simple()),
            used: Mutex::new(Instant::now()),
            alive: AtomicBool::new(true),
            stopping: AtomicBool::new(false),
            stderr,
        });
        inst.cdp.call("Target.setDiscoverTargets", json!({"discover": true}), None).await?;
        // Nothing lands outside the sandbox's view on its own.
        inst.cdp.call("Browser.setDownloadBehavior", json!({"behavior": "deny"}), None).await?;
        tokio::spawn(events(self.me.clone(), Arc::downgrade(&inst), ev_rx));
        let (me, weak) = (self.me.clone(), Arc::downgrade(&inst));
        tokio::spawn(async move {
            let _ = closed_rx.await;
            if let (Some(b), Some(i)) = (me.upgrade(), weak.upgrade()) {
                b.exited(&i);
            }
        });
        let (me, weak) = (self.me.clone(), Arc::downgrade(&inst));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let (Some(b), Some(i)) = (me.upgrade(), weak.upgrade()) else { return };
                if !i.alive.load(Ordering::Relaxed) {
                    return;
                }
                let (watched, empty) = {
                    let st = i.st.lock().unwrap();
                    let watched = st.tabs.iter().any(|t| t.rec.is_some() || t.viewers.iter().any(|v| !v.gone.load(Ordering::Relaxed)));
                    (watched, st.tabs.is_empty())
                };
                let limit = if empty { EMPTY_STOP } else { IDLE_STOP };
                if !watched && i.used.lock().unwrap().elapsed() > limit {
                    tracing::info!(workspace_id = %i.workspace_id, empty, "browser idle, stopping");
                    b.quit(&i).await;
                    return;
                }
            }
        });
        Ok(inst)
    }

    /// Keep live headless browsers within [`MAX_CONCURRENT_BROWSERS`] by cleanly stopping
    /// the least-recently-used unwatched instance (preferring ones with zero open tabs).
    async fn evict_for_capacity(&self, incoming_workspace: &str) {
        loop {
            let victim = {
                let running = self.running.lock().unwrap();
                if running.len() < MAX_CONCURRENT_BROWSERS {
                    None
                } else {
                    let candidates: Vec<(String, bool, bool, Instant)> = running
                        .iter()
                        .filter(|(ws, _)| ws.as_str() != incoming_workspace)
                        .map(|(ws, inst)| {
                            let (watched, empty) = {
                                let st = inst.st.lock().unwrap();
                                let watched = st.tabs.iter().any(|t| t.rec.is_some() || t.viewers.iter().any(|v| !v.gone.load(Ordering::Relaxed)));
                                (watched, st.tabs.is_empty())
                            };
                            let used = *inst.used.lock().unwrap();
                            (ws.clone(), watched, empty, used)
                        })
                        .collect();
                    pick_eviction_victim(&candidates).and_then(|ws| running.get(ws).cloned())
                }
            };
            let Some(v) = victim else { break };
            tracing::info!(workspace_id = %v.workspace_id, "browser concurrency limit reached, stopping least recently used browser");
            self.quit(&v).await;
        }
    }

    /// Open the workspace's browser as a window on this computer's screen (see
    /// [`BrowserWindowParams`]). The headless one stops first: a profile runs in one browser.
    pub async fn open_window(&self, p: BrowserWindowParams) -> Result<BrowserInfo, RpcError> {
        let url = p.url.as_deref().map(browser_url).transpose().map_err(RpcError::invalid_params)?;
        let ws = p.workspace_id.clone();
        let _g = self.starting.lock().await;
        if self.window(&ws).is_some() {
            return Ok(self.info_for(&ws));
        }
        if self.ctx.store.workspace_get(&ws).map_err(|e| RpcError::internal(e.to_string()))?.is_none() {
            return Err(RpcError::not_found("no such workspace"));
        }
        let bin = find_browser().ok_or_else(|| RpcError::new(codes::UNAVAILABLE, self.support().detail))?;
        if let Some(i) = self.instance(&ws) {
            self.quit(&i).await;
        }
        let started = async {
            let profile = self.profile_dir(&ws);
            crate::config::create_private_dir(&profile).context("browser profile folder")?;
            let proxy = EgressProxy::start(Arc::new(BrowserNet { ctx: self.ctx.clone(), workspace_id: ws.clone(), browsers: self.me.clone(), window: true })).await?;
            let mut cmd = tokio::process::Command::new(&bin);
            cmd.args(window_args(&profile, proxy.http_port, url.as_deref()))
                .envs(window_env(&p.env))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped());
            let group = crate::cgroups::shared(&format!("browser_{ws}"));
            // SAFETY: only async-signal-safe calls (prctl, open, write) between fork and exec.
            #[cfg(target_os = "linux")]
            unsafe {
                cmd.pre_exec(move || {
                    // Its proxy is this host's: it closes, as you would close it, when the host goes.
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    if let Some(g) = &group {
                        g.join();
                    }
                    Ok(())
                });
            }
            #[cfg(not(target_os = "linux"))]
            let _ = group;
            let mut child = cmd.spawn().with_context(|| format!("could not run {}", bin.display()))?;
            let pid = child.id().ok_or_else(|| anyhow!("the browser quit at once"))?;
            let stderr: Arc<Mutex<VecDeque<String>>> = Arc::default();
            if let Some(err) = child.stderr.take() {
                let keep = stderr.clone();
                tokio::spawn(async move {
                    use tokio::io::AsyncBufReadExt;
                    let mut lines = tokio::io::BufReader::new(err).lines();
                    while let Ok(Some(l)) = lines.next_line().await {
                        let mut k = keep.lock().unwrap();
                        k.push_back(l);
                        while k.len() > STDERR_KEPT {
                            k.pop_front();
                        }
                    }
                });
            }
            anyhow::Ok((child, stderr, Arc::new(Window { pid, blocked: Mutex::default(), _proxy: proxy })))
        };
        let (mut child, stderr, win) = match started.await {
            Ok(x) => x,
            Err(e) => {
                self.publish(&ws);
                return Err(RpcError::new(codes::UNAVAILABLE, format!("the browser's window did not open: {e:#}")));
            }
        };
        self.errors.lock().unwrap().remove(&ws);
        self.windows.lock().unwrap().insert(ws.clone(), win.clone());
        self.ctx.audit.log("browser.window", json!({"workspace_id": ws, "url": url}));
        self.publish(&ws);
        let (me, id) = (self.me.clone(), ws.clone());
        tokio::spawn(async move {
            let began = Instant::now();
            let status = child.wait().await;
            let Some(b) = me.upgrade() else { return };
            {
                let mut all = b.windows.lock().unwrap();
                if all.get(&id).is_some_and(|w| Arc::ptr_eq(w, &win)) {
                    all.remove(&id);
                }
            }
            // Gone before anyone could have used it: it never showed (no display, or the
            // profile is open in another browser).
            if began.elapsed() < Duration::from_secs(3) {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let how = status.map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                let tail = stderr.lock().unwrap().iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
                tracing::warn!(workspace_id = %id, "browser window closed at once: {how} {tail}");
                let extra = if tail.is_empty() { String::new() } else { format!(" {tail}") };
                b.errors.lock().unwrap().insert(id.clone(), format!("The browser's window closed as soon as it opened ({how}).{extra}"));
            }
            b.ctx.audit.log("browser.window_closed", json!({"workspace_id": id}));
            b.publish(&id);
        });
        Ok(self.info_for(&ws))
    }

    /// The browser's pipe closed: it quit, or crashed.
    fn exited(&self, inst: &Arc<Instance>) {
        inst.alive.store(false, Ordering::Relaxed);
        let ws = inst.workspace_id.clone();
        {
            let mut running = self.running.lock().unwrap();
            if running.get(&ws).is_some_and(|i| Arc::ptr_eq(i, inst)) {
                running.remove(&ws);
            }
        }
        if !inst.stopping.load(Ordering::Relaxed) {
            let tail = inst.stderr_tail();
            tracing::warn!(workspace_id = %ws, "browser quit unexpectedly: {tail}");
            self.errors.lock().unwrap().insert(ws.clone(), format!("The browser quit unexpectedly.{}", if tail.is_empty() { String::new() } else { format!(" {tail}") }));
        }
        self.publish(&ws);
    }

    /// Ask the browser to quit (it saves its cookies), then make sure.
    async fn quit(&self, inst: &Arc<Instance>) {
        inst.stopping.store(true, Ordering::Relaxed);
        let _ = inst.cdp.call_within("Browser.close", json!({}), None, Duration::from_secs(5)).await;
        let child = inst.child.lock().unwrap().take();
        if let Some(mut c) = child {
            if tokio::time::timeout(Duration::from_secs(5), c.wait()).await.is_err() {
                let _ = c.start_kill();
                let _ = c.wait().await;
            }
        }
        self.exited(inst);
    }

    // ---- What clients ask for ----

    pub async fn open(&self, p: BrowserOpenParams) -> Result<BrowserTab, RpcError> {
        let url = p.url.as_deref().map(browser_url).transpose().map_err(RpcError::invalid_params)?;
        let inst = self.ensure(&p.workspace_id).await?;
        let (w, h) = clamp_size(p.width, p.height);
        let tab = self.new_tab(&inst, None, w, h, clamp_scale(p.scale)).await.map_err(rpc)?;
        if let Some(u) = url {
            inst.call(&tab, "Page.navigate", json!({"url": u})).await.map_err(rpc)?;
        }
        self.ctx.audit.log("browser.open_tab", json!({"workspace_id": p.workspace_id, "tab_id": tab}));
        inst.describe_tab(&tab).ok_or_else(|| RpcError::not_found("the tab closed"))
    }

    /// Open a tab and set it up: events on, its size, an ordinary user agent.
    async fn new_tab(&self, inst: &Arc<Instance>, session_id: Option<&str>, w: u32, h: u32, scale: f32) -> Result<String> {
        self.make_room(inst).await;
        // The page's size is set below (a size here is only for new windows).
        // A window of its own (there is nothing to see of it): a tab behind another in the
        // same window is not drawn at all, so the one you switched away from, or an agent's
        // while you look at yours, would stand still and send no picture.
        let r = inst.cdp.call("Target.createTarget", json!({"url": "about:blank", "newWindow": true}), None).await?;
        let id = r["targetId"].as_str().ok_or_else(|| anyhow!("no target id"))?.to_string();
        self.adopt(inst, &id, session_id.map(str::to_string), None, w, h, scale).await?;
        Ok(id)
    }

    #[allow(clippy::too_many_arguments)]
    async fn adopt(&self, inst: &Arc<Instance>, target_id: &str, session_id: Option<String>, opener: Option<String>, w: u32, h: u32, scale: f32) -> Result<()> {
        let r = inst.cdp.call("Target.attachToTarget", json!({"targetId": target_id, "flatten": true}), None).await?;
        let s = r["sessionId"].as_str().ok_or_else(|| anyhow!("no session id"))?.to_string();
        {
            let mut st = inst.st.lock().unwrap();
            if st.tabs.iter().any(|t| t.id == target_id) {
                return Ok(());
            }
            st.tabs.push(Tab {
                id: target_id.to_string(),
                cdp: s.clone(),
                url: "about:blank".into(),
                title: String::new(),
                loading: false,
                session_id,
                width: w,
                height: h,
                scale,
                back: false,
                forward: false,
                used: Instant::now(),
                viewers: vec![],
                last_frame: None,
                casting: false,
                moving: false,
                frame_at: None,
                quick: 0,
                calming: false,
                opener,
                favicon: None,
                cursor: None,
                dialog: None,
                passkey_prompt: 0,
                world: None,
                pointer: (0.0, 0.0),
                probing: false,
                rec: None,
                pressed: None,
                log: VecDeque::new(),
                log_seq: 0,
                log_read: 0,
                loads: watch::channel(0).0,
            });
        }
        let c = |m: &'static str, p: Value| {
            let s = s.clone();
            async move { inst.cdp.call(m, p, Some(&s)).await }
        };
        c("Page.enable", json!({})).await?;
        c("Runtime.enable", json!({})).await?;
        c("Log.enable", json!({})).await?;
        // Binding scoped to PAGE_WORLD so the page's own scripts never see it.
        c("Runtime.addBinding", json!({"name": PASSKEY_BINDING, "executionContextName": PAGE_WORLD})).await?;
        // Our helpers, in every page and frame from its start (the <select> menu has to be
        // there before the first press, and the passkey bridge listens for WebAuthn calls).
        let world_js = format!("{PAGE_JS}\n{}", passkey_bridge_js(&inst.passkey_event));
        c("Page.addScriptToEvaluateOnNewDocument", json!({"source": world_js, "worldName": PAGE_WORLD, "runImmediately": true})).await?;
        c("Page.addScriptToEvaluateOnNewDocument", json!({"source": passkey_hook_js(&inst.passkey_event), "runImmediately": true})).await?;
        c("Emulation.setDeviceMetricsOverride", json!({"width": w, "height": h, "deviceScaleFactor": scale, "mobile": false})).await?;
        if !inst.user_agent.is_empty() {
            c("Emulation.setUserAgentOverride", json!({"userAgent": inst.user_agent})).await?;
        }
        inst.touch();
        self.publish(&inst.workspace_id);
        Ok(())
    }

    /// At most [`MAX_BROWSER_TABS`]: the agent tab used longest ago, with
    /// nobody watching, makes way.
    async fn make_room(&self, inst: &Arc<Instance>) {
        let victim = {
            let st = inst.st.lock().unwrap();
            if st.tabs.len() < MAX_BROWSER_TABS {
                return;
            }
            st.tabs.iter().filter(|t| t.session_id.is_some() && t.viewers.iter().all(|v| v.gone.load(Ordering::Relaxed))).min_by_key(|t| t.used).map(|t| t.id.clone())
        };
        if let Some(id) = victim {
            let _ = inst.cdp.call("Target.closeTarget", json!({"targetId": id}), None).await;
            self.forget_tab(inst, &id);
        }
    }

    fn forget_tab(&self, inst: &Arc<Instance>, tab_id: &str) {
        let removed = {
            let mut st = inst.st.lock().unwrap();
            let before = st.tabs.len();
            st.tabs.retain(|t| t.id != tab_id);
            st.tabs.len() != before
        };
        if removed {
            self.session_tabs.lock().unwrap().retain(|_, t| t != tab_id);
            self.publish(&inst.workspace_id);
        }
    }

    pub async fn navigate(&self, p: BrowserNavigateParams) -> Result<BrowserTab, RpcError> {
        let inst = self.by_tab(&p.tab_id)?;
        inst.touch();
        match (p.url.as_deref(), p.action) {
            (Some(u), None) => {
                let url = browser_url(u).map_err(RpcError::invalid_params)?;
                inst.call(&p.tab_id, "Page.navigate", json!({"url": url})).await.map_err(rpc)?;
            }
            (None, Some(a)) => go(&inst, &p.tab_id, a).await.map_err(rpc)?,
            _ => return Err(RpcError::invalid_params("give either url or action")),
        }
        inst.describe_tab(&p.tab_id).ok_or_else(|| RpcError::not_found("the tab closed"))
    }

    pub async fn resize(&self, p: BrowserResizeParams) -> Result<BrowserTab, RpcError> {
        let inst = self.by_tab(&p.tab_id)?;
        let (w, h) = clamp_size(Some(p.width), Some(p.height));
        let k = match p.scale {
            Some(k) if k.is_finite() => clamp_scale(Some(k)),
            _ => inst.describe_tab(&p.tab_id).map(|t| t.scale).unwrap_or(1.0),
        };
        // The page is drawn at the display's own pixels, as a browser window on it would be:
        // at 1 a HiDPI screen shows every page pixel stretched over several of its own.
        inst.call(&p.tab_id, "Emulation.setDeviceMetricsOverride", json!({"width": w, "height": h, "deviceScaleFactor": k, "mobile": false})).await.map_err(rpc)?;
        let restart = {
            let mut st = inst.st.lock().unwrap();
            let Some(t) = st.tabs.iter_mut().find(|t| t.id == p.tab_id) else { return Err(RpcError::not_found("no such tab")) };
            t.width = w;
            t.height = h;
            t.scale = k;
            t.casting.then(|| t.cast_params())
        };
        if let Some(params) = restart {
            // The picture's size cap follows the page's.
            if let Some(s) = inst.tab_session(&p.tab_id) {
                inst.cdp.send("Page.stopScreencast", json!({}), Some(&s));
            }
            let _ = inst.call(&p.tab_id, "Page.startScreencast", params).await;
        }
        self.publish(&inst.workspace_id);
        inst.describe_tab(&p.tab_id).ok_or_else(|| RpcError::not_found("the tab closed"))
    }

    pub async fn attach(&self, tab_id: &str) -> Result<Attachment, RpcError> {
        let inst = self.by_tab(tab_id)?;
        inst.touch();
        let inner = Arc::new(ViewerInner::default());
        {
            let mut st = inst.st.lock().unwrap();
            let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return Err(RpcError::not_found("no such tab")) };
            t.viewers.retain(|v| !v.gone.load(Ordering::Relaxed));
            t.viewers.push(inner.clone());
            if let Some(f) = &t.last_frame {
                inner.offer(f.clone());
            }
        }
        // A tab a page opened shares its opener's window: in front, so that it is drawn.
        let _ = tokio::time::timeout(CAST_PATIENCE, inst.call(tab_id, "Page.bringToFront", json!({}))).await;
        match tokio::time::timeout(CAST_PATIENCE, inst.start_cast(tab_id)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                // Nothing is left behind: a viewer kept here would make the next attach look
                // served while no pictures come.
                inner.gone.store(true, Ordering::Relaxed);
                return Err(rpc(e));
            }
            // The browser is slow to answer: the viewer gets the last picture now and the
            // rest when the screencast does start, instead of waiting here with nothing.
            Err(_) => {
                tracing::warn!("browser: the screencast of {tab_id} is slow to start");
                let (inst, id) = (inst.clone(), tab_id.to_string());
                tokio::spawn(async move {
                    if let Err(e) = inst.start_cast(&id).await {
                        tracing::warn!("browser: the screencast of {id} did not start: {e:#}");
                    }
                });
            }
        }
        Ok(Attachment { tab_id: tab_id.to_string(), workspace_id: inst.workspace_id.clone(), inner, browsers: self.me.clone(), task: None })
    }

    pub async fn input(&self, p: BrowserInputParams) -> Result<(), RpcError> {
        let inst = self.by_tab(&p.tab_id)?;
        inst.touch();
        let s = inst.tab_session(&p.tab_id).ok_or_else(|| RpcError::not_found("no such tab"))?;
        // A page waiting on its dialog takes nothing else (the browser would hold the
        // click until it is answered, and everything after it).
        if inst.st.lock().unwrap().tabs.iter().any(|t| t.id == p.tab_id && t.dialog.is_some()) {
            return Ok(());
        }
        if let BrowserInput::Mouse { x, y, .. } | BrowserInput::Wheel { x, y, .. } = &p.input {
            self.pointer_at(&inst, &p.tab_id, *x, *y);
        }
        let events: Vec<(&str, Value)> = match p.input {
            BrowserInput::Mouse { phase, x, y, button, clicks, mods } => {
                let held = {
                    let mut st = inst.st.lock().unwrap();
                    let Some(t) = st.tabs.iter_mut().find(|t| t.id == p.tab_id) else { return Err(RpcError::not_found("no such tab")) };
                    match phase {
                        BrowserPointer::Down => t.pressed = Some(button.unwrap_or(BrowserButton::Left)),
                        BrowserPointer::Up => {}
                        BrowserPointer::Move => {}
                    }
                    let held = t.pressed;
                    if phase == BrowserPointer::Up {
                        t.pressed = None;
                    }
                    held
                };
                let (kind, b) = match phase {
                    BrowserPointer::Down => ("mousePressed", button.or(held)),
                    BrowserPointer::Up => ("mouseReleased", button.or(held)),
                    BrowserPointer::Move => ("mouseMoved", held),
                };
                let buttons = if phase == BrowserPointer::Up { 0 } else { held.map(button_bit).unwrap_or(0) };
                vec![("Input.dispatchMouseEvent", json!({
                    "type": kind, "x": x, "y": y, "button": b.map(button_name).unwrap_or("none"), "buttons": buttons,
                    "clickCount": if phase == BrowserPointer::Move { 0 } else { clicks.unwrap_or(1) }, "modifiers": keys::mod_bits(&mods)
                }))]
            }
            BrowserInput::Wheel { x, y, dx, dy, mods } => vec![("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy, "modifiers": keys::mod_bits(&mods)}))],
            BrowserInput::Key { key, text, mods } => keys::press(&key, text.as_deref(), &mods).into_iter().map(|e| ("Input.dispatchKeyEvent", e)).collect(),
            BrowserInput::Text { text } => vec![("Input.insertText", json!({"text": text}))],
        };
        for (m, params) in events {
            inst.cdp.call(m, params, Some(&s)).await.map_err(rpc)?;
        }
        Ok(())
    }

    /// The pointer is at (x, y) of a tab: ask the page what it should look like there, one
    /// question at a time, the newest place last.
    fn pointer_at(&self, inst: &Arc<Instance>, tab_id: &str, x: f32, y: f32) {
        {
            let mut st = inst.st.lock().unwrap();
            let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
            t.pointer = (x, y);
            if t.probing {
                return;
            }
            t.probing = true;
        }
        let (me, inst, tab_id) = (self.me.clone(), inst.clone(), tab_id.to_string());
        tokio::spawn(async move {
            loop {
                let Some(at) = inst.st.lock().unwrap().tabs.iter().find(|t| t.id == tab_id).map(|t| t.pointer) else { return };
                let look = inst.in_world(&tab_id, &format!("__agenthost.cursorAt({}, {})", at.0, at.1), false).await.ok();
                let look = look.as_ref().and_then(Value::as_str).filter(|c| !matches!(*c, "default" | "auto" | "")).map(str::to_string);
                let changed = {
                    let mut st = inst.st.lock().unwrap();
                    let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
                    let changed = t.cursor != look;
                    t.cursor = look;
                    if t.pointer == at {
                        t.probing = false;
                    }
                    (changed, t.pointer == at)
                };
                if changed.0 {
                    if let Some(b) = me.upgrade() {
                        b.publish(&inst.workspace_id);
                    }
                }
                if changed.1 {
                    return;
                }
            }
        });
    }

    pub async fn selection(&self, tab_id: &str) -> Result<BrowserSelection, RpcError> {
        let inst = self.by_tab(tab_id)?;
        let r = inst.call(tab_id, "Runtime.evaluate", json!({"expression": "String(getSelection())", "returnByValue": true})).await.map_err(rpc)?;
        Ok(BrowserSelection { text: r["result"]["value"].as_str().unwrap_or_default().to_string() })
    }

    pub async fn close_tab(&self, tab_id: &str) -> Result<(), RpcError> {
        let inst = self.by_tab(tab_id)?;
        let _ = inst.cdp.call("Target.closeTarget", json!({"targetId": tab_id}), None).await;
        self.forget_tab(&inst, tab_id);
        Ok(())
    }

    pub async fn stop(&self, workspace_id: &str) {
        self.errors.lock().unwrap().remove(workspace_id);
        if let Some(w) = self.window(workspace_id) {
            // The task waiting on it says so when it has gone.
            w.close();
        }
        match self.instance(workspace_id) {
            Some(i) => self.quit(&i).await,
            None => self.publish(workspace_id),
        }
    }

    /// Stop the browser and delete its profile: signed out of everything.
    pub async fn clear(&self, workspace_id: &str) -> Result<(), RpcError> {
        let _g = self.starting.lock().await;
        if self.window(workspace_id).is_some() {
            return Err(RpcError::new(codes::UNAVAILABLE, "the browser is open in a window: close it first"));
        }
        if let Some(i) = self.instance(workspace_id) {
            self.quit(&i).await;
        }
        let dir = self.profile_dir(workspace_id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| RpcError::internal(format!("could not delete the browser's data: {e}")))?;
        }
        self.ctx.audit.log("browser.clear", json!({"workspace_id": workspace_id}));
        self.publish(workspace_id);
        Ok(())
    }

    /// Call the workspace's browser directly (tests only; nothing outside
    /// this process can reach it).
    #[doc(hidden)]
    pub async fn raw_call(&self, workspace_id: &str, method: &str, params: Value) -> Result<Value, RpcError> {
        let inst = self.ensure(workspace_id).await?;
        inst.cdp.call(method, params, None).await.map_err(rpc)
    }

    /// The host is shutting down: let every browser save its cookies.
    pub async fn close_all(&self) {
        for w in self.windows.lock().unwrap().values() {
            w.close();
        }
        let all: Vec<Arc<Instance>> = self.running.lock().unwrap().values().cloned().collect();
        futures::future::join_all(all.iter().map(|i| self.quit(i))).await;
    }
}

fn screencast_params(w: u32, h: u32, scale: f32, jpeg: bool) -> Value {
    let px = |v: u32| ((v as f32 * scale).ceil() as u32).min(MAX_FRAME_SIDE);
    let mut p = json!({"format": if jpeg { "jpeg" } else { "png" }, "maxWidth": px(w), "maxHeight": px(h), "everyNthFrame": 1});
    if jpeg {
        p["quality"] = json!(FRAME_QUALITY);
    }
    p
}

/// Whether a picture (base64) is a JPEG; the others are PNG.
fn is_jpeg(data: &str) -> bool {
    data.starts_with("/9j/")
}

fn clamp_scale(k: Option<f32>) -> f32 {
    k.filter(|k| k.is_finite()).map_or(1.0, |k| k.clamp(1.0, BROWSER_MAX_SCALE))
}

/// Choose which running workspace browser to stop when at [`MAX_CONCURRENT_BROWSERS`].
/// Never picks a watched/recorded browser; prefers browsers with zero open tabs, then
/// the oldest `used` timestamp.
fn pick_eviction_victim(candidates: &[(String, bool, bool, Instant)]) -> Option<&str> {
    candidates
        .iter()
        .filter(|(_, watched, _, _)| !*watched)
        .min_by_key(|(_, _, empty, used)| (!*empty, *used))
        .map(|(ws, _, _, _)| ws.as_str())
}

/// Wait for a moving page to be still, then ask for exact pictures again. Asking makes the
/// browser send one, so the last thing shown of a page at rest is exact.
async fn calm(inst: Weak<Instance>, tab_id: String) {
    loop {
        let wait = {
            let Some(i) = inst.upgrade() else { return };
            let mut st = i.st.lock().unwrap();
            let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
            let quiet = t.frame_at.map_or(STILL_AFTER, |at| at.elapsed());
            if quiet >= STILL_AFTER || !t.casting {
                (t.calming, t.moving, t.quick) = (false, false, 0);
                if t.casting && t.rec.is_none() {
                    i.cdp.send("Page.stopScreencast", json!({}), Some(&t.cdp));
                    i.cdp.send("Page.startScreencast", t.cast_params(), Some(&t.cdp));
                }
                return;
            }
            STILL_AFTER - quiet
        };
        tokio::time::sleep(wait).await;
    }
}

fn button_name(b: BrowserButton) -> &'static str {
    match b {
        BrowserButton::Left => "left",
        BrowserButton::Middle => "middle",
        BrowserButton::Right => "right",
    }
}

fn button_bit(b: BrowserButton) -> u32 {
    match b {
        BrowserButton::Left => 1,
        BrowserButton::Right => 2,
        BrowserButton::Middle => 4,
    }
}

/// Back, forward, reload or stop.
async fn go(inst: &Instance, tab_id: &str, a: BrowserAction) -> Result<()> {
    match a {
        BrowserAction::Reload => inst.call(tab_id, "Page.reload", json!({})).await.map(drop),
        BrowserAction::Stop => inst.call(tab_id, "Page.stopLoading", json!({})).await.map(drop),
        BrowserAction::AcceptDialog | BrowserAction::DismissDialog => {
            let asked = inst.st.lock().unwrap().tabs.iter().find(|t| t.id == tab_id).and_then(|t| t.dialog.clone()).ok_or_else(|| anyhow!("the page is not asking anything"))?;
            let mut answer = json!({"accept": a == BrowserAction::AcceptDialog});
            if let Some(text) = asked.default_text.filter(|_| a == BrowserAction::AcceptDialog) {
                answer["promptText"] = json!(text);
            }
            inst.call(tab_id, "Page.handleJavaScriptDialog", answer).await.map(drop)
        }
        BrowserAction::Back | BrowserAction::Forward => {
            let h = inst.call(tab_id, "Page.getNavigationHistory", json!({})).await?;
            let i = h["currentIndex"].as_i64().unwrap_or(0) + if a == BrowserAction::Back { -1 } else { 1 };
            let Some(entry) = h["entries"].as_array().and_then(|e| e.get(usize::try_from(i).ok()?)) else {
                return Err(anyhow!("nothing to go {}", if a == BrowserAction::Back { "back to" } else { "forward to" }));
            };
            inst.call(tab_id, "Page.navigateToHistoryEntry", json!({"entryId": entry["id"]})).await.map(drop)
        }
    }
}

/// Whether there is somewhere to go back or forward to.
async fn refresh_history(b: Weak<Browsers>, inst: Weak<Instance>, tab_id: String) {
    let Some(i) = inst.upgrade() else { return };
    let Ok(h) = i.call(&tab_id, "Page.getNavigationHistory", json!({})).await else { return };
    let cur = h["currentIndex"].as_i64().unwrap_or(0);
    let n = h["entries"].as_array().map(|e| e.len() as i64).unwrap_or(0);
    let changed = {
        let mut st = i.st.lock().unwrap();
        let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let (back, fwd) = (cur > 0, cur + 1 < n);
        let changed = (t.back, t.forward) != (back, fwd);
        (t.back, t.forward) = (back, fwd);
        changed
    };
    if changed {
        if let Some(b) = b.upgrade() {
            b.publish(&i.workspace_id);
        }
    }
}

/// The site's icon, once the page has loaded (`__agenthost.favicon`).
async fn refresh_favicon(b: Weak<Browsers>, inst: Weak<Instance>, tab_id: String) {
    let Some(i) = inst.upgrade() else { return };
    let icon = tokio::time::timeout(FAVICON_WAIT, i.in_world(&tab_id, "__agenthost.favicon()", true)).await.ok().and_then(Result::ok);
    let icon = icon.as_ref().and_then(Value::as_str).filter(|d| !d.is_empty() && d.len() < 40_000).map(str::to_string);
    let changed = {
        let mut st = i.st.lock().unwrap();
        let Some(t) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        let changed = t.favicon != icon;
        t.favicon = icon;
        changed
    };
    if changed {
        if let Some(b) = b.upgrade() {
            b.publish(&i.workspace_id);
        }
    }
}

fn console_text(args: &Value) -> String {
    args.as_array()
        .map(|a| {
            a.iter()
                .map(|x| match &x["value"] {
                    Value::String(s) => s.clone(),
                    Value::Null => x["description"].as_str().or(x["type"].as_str()).unwrap_or("").to_string(),
                    v => v.to_string(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// Everything the browser tells us, in order.
async fn events(b: Weak<Browsers>, inst: Weak<Instance>, mut rx: mpsc::UnboundedReceiver<CdpEvent>) {
    while let Some(ev) = rx.recv().await {
        let (Some(br), Some(i)) = (b.upgrade(), inst.upgrade()) else { return };
        let p = &ev.params;
        let mut publish = false;
        match (ev.session.as_deref(), ev.method.as_str()) {
            (None, "Target.targetCreated") => {
                // A page a tab opened (a sign-in popup) belongs with it.
                let t = &p["targetInfo"];
                let opener = t["openerId"].as_str().unwrap_or("");
                // It is as large and as sharp as the tab it came from.
                let owner = if t["type"] == "page" && !opener.is_empty() {
                    i.st.lock().unwrap().tabs.iter().find(|x| x.id == opener).map(|x| (x.session_id.clone(), x.width, x.height, x.scale))
                } else {
                    None
                };
                if let (Some((owner, w, h, k)), Some(id)) = (owner, t["targetId"].as_str()) {
                    let (br2, i2, id, opener) = (br.clone(), i.clone(), id.to_string(), opener.to_string());
                    tokio::spawn(async move {
                        if let Err(e) = br2.adopt(&i2, &id, owner, Some(opener), w, h, k).await {
                            tracing::debug!("browser: popup not adopted: {e:#}");
                        }
                    });
                }
            }
            (None, "Target.targetInfoChanged") => {
                let t = &p["targetInfo"];
                let id = t["targetId"].as_str().unwrap_or("");
                let mut st = i.st.lock().unwrap();
                if let Some(tab) = st.tabs.iter_mut().find(|x| x.id == id) {
                    let (url, title) = (t["url"].as_str().unwrap_or("").to_string(), t["title"].as_str().unwrap_or("").to_string());
                    if tab.url != url || tab.title != title {
                        tab.url = url;
                        tab.title = title;
                        publish = true;
                    }
                }
            }
            (None, "Target.targetDestroyed") | (None, "Target.detachedFromTarget") => {
                if let Some(id) = p["targetId"].as_str() {
                    br.forget_tab(&i, id);
                }
            }
            (Some(s), m) => {
                let mut st = i.st.lock().unwrap();
                let Some(tab) = st.tabs.iter_mut().find(|t| t.cdp == s) else { continue };
                match m {
                    "Page.screencastFrame" => {
                        i.cdp.send("Page.screencastFrameAck", json!({"sessionId": p["sessionId"]}), Some(s));
                        let Some(data) = p["data"].as_str() else { continue };
                        // Pictures coming quickly are the page moving: JPEG keeps up with
                        // that, and they turn exact again once it is still (`calm`).
                        let now = Instant::now();
                        tab.quick = if tab.frame_at.is_some_and(|at| now.duration_since(at) < MOVING_GAP) { tab.quick.saturating_add(1) } else { 0 };
                        tab.frame_at = Some(now);
                        if !tab.moving && tab.quick >= MOVING_FRAMES {
                            tab.moving = true;
                            if tab.casting && tab.rec.is_none() {
                                i.cdp.send("Page.stopScreencast", json!({}), Some(s));
                                i.cdp.send("Page.startScreencast", tab.cast_params(), Some(s));
                            }
                        }
                        if tab.moving && !tab.calming {
                            tab.calming = true;
                            tokio::spawn(calm(inst.clone(), tab.id.clone()));
                        }
                        let md = &p["metadata"];
                        let f = Arc::new(Frame {
                            data: Arc::from(data),
                            width: md["deviceWidth"].as_f64().map(|v| v.round() as u32).unwrap_or(tab.width),
                            height: md["deviceHeight"].as_f64().map(|v| v.round() as u32).unwrap_or(tab.height),
                        });
                        tab.viewers.retain(|v| !v.gone.load(Ordering::Relaxed));
                        for v in &tab.viewers {
                            v.offer(f.clone());
                        }
                        if let Some(r) = tab.rec.as_ref().filter(|_| is_jpeg(&f.data)) {
                            r.offer(f.data.clone());
                        }
                        tab.last_frame = Some(f);
                        if tab.viewers.is_empty() && tab.rec.is_none() && tab.casting {
                            tab.casting = false;
                            i.cdp.send("Page.stopScreencast", json!({}), Some(s));
                        }
                    }
                    "Page.frameStartedLoading" if p["frameId"] == tab.id.as_str() => {
                        tab.world = None;
                        tab.loading = true;
                        tab.passkey_prompt = 0;
                        publish = true;
                    }
                    "Page.frameStoppedLoading" if p["frameId"] == tab.id.as_str() => {
                        tab.loading = false;
                        tab.loads.send_modify(|n| *n += 1);
                        publish = true;
                        tokio::spawn(refresh_history(b.clone(), inst.clone(), tab.id.clone()));
                        tokio::spawn(refresh_favicon(b.clone(), inst.clone(), tab.id.clone()));
                    }
                    "Runtime.executionContextsCleared" => tab.world = None,
                    "Runtime.bindingCalled" if p["name"] == PASSKEY_BINDING => {
                        tab.passkey_prompt = tab.passkey_prompt.saturating_add(1);
                        tab.note("[passkey] the page asked for a passkey or security key; open the browser in a window to complete it".into());
                        publish = true;
                    }
                    "Page.javascriptDialogClosed" => {
                        publish = tab.dialog.take().is_some();
                    }
                    "Page.navigatedWithinDocument" => {
                        tokio::spawn(refresh_history(b.clone(), inst.clone(), tab.id.clone()));
                    }
                    "Page.javascriptDialogOpening" => {
                        let kind = p["type"].as_str().unwrap_or("dialog");
                        // In a tab of yours that you are watching, the page waits for your
                        // answer, as in any browser (leaving a page is never held up).
                        tab.viewers.retain(|v| !v.gone.load(Ordering::Relaxed));
                        if tab.session_id.is_none() && !tab.viewers.is_empty() && kind != "beforeunload" {
                            tab.dialog = Some(BrowserDialog {
                                kind: kind.to_string(),
                                message: snapshot_short(p["message"].as_str().unwrap_or("")),
                                default_text: (kind == "prompt").then(|| p["defaultPrompt"].as_str().unwrap_or("").to_string()),
                            });
                            drop(st);
                            br.publish(&i.workspace_id);
                            continue;
                        }
                        // Nobody sees an agent's: say yes, and say so.
                        tab.note(format!("[dialog] a {kind} said {:?} and was accepted", p["message"].as_str().unwrap_or("")));
                        let mut answer = json!({"accept": true});
                        if kind == "prompt" {
                            answer["promptText"] = p["defaultPrompt"].clone();
                        }
                        i.cdp.send("Page.handleJavaScriptDialog", answer, Some(s));
                    }
                    "Runtime.consoleAPICalled" => {
                        let kind = p["type"].as_str().unwrap_or("log");
                        tab.note(format!("[console.{kind}] {}", snapshot_short(&console_text(&p["args"]))));
                    }
                    "Runtime.exceptionThrown" => {
                        let d = &p["exceptionDetails"];
                        let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("an exception");
                        tab.note(format!("[uncaught] {}", snapshot_short(text)));
                    }
                    "Log.entryAdded" => {
                        let e = &p["entry"];
                        if matches!(e["level"].as_str(), Some("error" | "warning")) {
                            let url = e["url"].as_str().map(|u| format!(" ({u})")).unwrap_or_default();
                            tab.note(format!("[{}] {}{url}", e["level"].as_str().unwrap_or(""), snapshot_short(e["text"].as_str().unwrap_or(""))));
                        }
                    }
                    "Inspector.targetCrashed" => {
                        tab.note("[crash] the page crashed; reload it".into());
                        tab.loading = false;
                        publish = true;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if publish {
            br.publish(&i.workspace_id);
        }
    }
}

fn snapshot_short(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() > 2000 {
        format!("{}…", s.chars().take(2000).collect::<String>())
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_reaches_the_passkey_relays() {
        let rules = vec!["vercel.com".to_string()];
        for h in PASSKEY_TUNNEL_HOSTS {
            assert!(crate::proxy::host_allowed(&browser_hosts(rules.clone(), true), h, 443), "{h}");
            assert!(!crate::proxy::host_allowed(&browser_hosts(rules.clone(), false), h, 443), "{h}");
        }
        assert!(!crate::proxy::host_allowed(&browser_hosts(rules.clone(), true), "example.com", 443));
        assert_eq!(browser_hosts(rules.clone(), false), rules);
    }

    #[test]
    fn passkey_hook_ignores_conditional_mediation_and_uses_event_bridge() {
        let ev = "__ah_pk_test123";
        let hook = passkey_hook_js(ev);
        let bridge = passkey_bridge_js(ev);
        assert!(hook.contains("CredentialsContainer") && hook.contains("publicKey") && hook.contains("conditional") && hook.contains(ev));
        assert!(!hook.contains(PASSKEY_BINDING), "main-world hook never references the isolated-world binding");
        assert!(bridge.contains(ev) && bridge.contains(PASSKEY_BINDING));
    }


    #[test]
    fn only_sites_the_rules_could_let_in_are_asked_about() {
        let rules = NetworkProfile { presets: vec![NetworkPreset::Github], custom_hosts: vec!["*.tryhackme.site".into(), "example.org:8443".into()] };
        // Not in the rules: worth asking.
        for (host, port) in [("fonts.gstatic.com", 443), ("tryhackme.site", 443), ("example.org", 443), ("93.184.216.34", 80), ("Example.COM.", 443)] {
            assert!(askable(&rules, host, port), "{host}:{port}");
        }
        // In the rules (by name, wildcard, port or preset), so refused for another reason;
        // or this computer and the local network, which no rule lets in.
        for (host, port) in [
            ("staging.tryhackme.site", 443),
            ("example.org", 8443),
            ("github.com", 443),
            ("localhost", 3000),
            ("app.localhost", 443),
            ("127.0.0.1", 8080),
            ("192.168.1.10", 80),
            ("[::1]", 443),
            ("169.254.169.254", 80),
        ] {
            assert!(!askable(&rules, host, port), "{host}:{port}");
        }
        // The open web includes every name.
        let web = NetworkProfile { presets: vec![NetworkPreset::Web], custom_hosts: vec![] };
        assert!(!askable(&web, "fonts.gstatic.com", 443));
        // As listed, and read back.
        for (host, port, entry) in [("a.example", 443, "a.example"), ("a.example", 80, "a.example"), ("a.example", 8443, "a.example:8443")] {
            assert_eq!(listed(host, port), entry);
            assert_eq!(unlisted(entry).0, host);
            assert!(unlisted(entry).1 == port || port == 80);
        }
    }

    #[test]
    fn the_browser_goes_through_the_proxy_and_keeps_its_profile() {
        let a = browser_args(Path::new("/data/browser/ws_1"), 4242);
        assert!(a.contains(&"--remote-debugging-pipe".to_string()));
        assert!(a.contains(&"--proxy-server=http://127.0.0.1:4242".to_string()));
        // Loopback too: Chromium skips the proxy for localhost unless told.
        assert!(a.contains(&"--proxy-bypass-list=<-loopback>".to_string()));
        assert!(a.contains(&"--user-data-dir=/data/browser/ws_1".to_string()));
        assert!(a.contains(&"--disable-extensions".to_string()));
        assert!(a.iter().any(|x| x.starts_with("--disable-features=") && x.contains("BackForwardCache")));
        assert!(!a.iter().any(|x| x.starts_with("--remote-debugging-port")));
        assert!(!a.iter().any(|x| x == "--no-sandbox"));
    }

    #[test]
    fn eviction_prefers_unwatched_empty_then_oldest() {
        let now = Instant::now();
        let old = now - Duration::from_secs(120);
        let mid = now - Duration::from_secs(60);
        let recent = now - Duration::from_secs(10);

        // Watched browsers are never evicted.
        let all_watched = vec![("ws_1".into(), true, true, old), ("ws_2".into(), true, false, recent)];
        assert_eq!(pick_eviction_victim(&all_watched), None);

        // Empty unwatched browser beats an older non-empty browser.
        let mix = vec![("ws_active".into(), false, false, old), ("ws_empty".into(), false, true, recent)];
        assert_eq!(pick_eviction_victim(&mix), Some("ws_empty"));

        // Among non-empty unwatched browsers, oldest wins and watched is skipped.
        let non_empty = vec![
            ("ws_watched".into(), true, false, old),
            ("ws_older".into(), false, false, mid),
            ("ws_newer".into(), false, false, recent),
        ];
        assert_eq!(pick_eviction_victim(&non_empty), Some("ws_older"));
    }

    #[test]
    fn sizes_are_kept_sane() {
        assert_eq!(clamp_size(None, None), BROWSER_DEFAULT_SIZE);
        assert_eq!(clamp_size(Some(10), Some(100_000)), (BROWSER_MIN_SIZE, BROWSER_MAX_SIZE));
    }

    #[tokio::test]
    async fn a_slow_viewer_gets_the_newest_frame_not_a_queue() {
        let inner = Arc::new(ViewerInner::default());
        let mut a = Attachment { tab_id: "t".into(), workspace_id: "w".into(), inner: inner.clone(), browsers: Weak::new(), task: None };
        let (tx, mut rx) = mpsc::unbounded_channel::<BrowserFrame>();
        a.start(move |f| {
            let tx = tx.clone();
            async move { tx.send(f).is_ok() }
        });
        let frame = |n: &str| Arc::new(Frame { data: Arc::from(n), width: 10, height: 10 });
        // Two go out unacknowledged; then it waits, keeping only the newest.
        inner.offer(frame("1"));
        let f1 = rx.recv().await.unwrap();
        inner.offer(frame("2"));
        let f2 = rx.recv().await.unwrap();
        for n in ["3", "4", "5"] {
            inner.offer(frame(n));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(rx.try_recv().is_err(), "no third frame before an ack");
        assert_eq!((f1.frame_id, f1.data.as_str(), f2.frame_id), (1, "1", 2));
        a.ack(1);
        let f3 = rx.recv().await.unwrap();
        assert_eq!((f3.frame_id, f3.data.as_str()), (3, "5"));
        drop(a);
        inner.offer(frame("6"));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(rx.try_recv().is_err(), "nothing after detaching");
    }
}
