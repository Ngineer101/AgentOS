//! The browser: a Chromium the host runs for each workspace, which agents
//! drive and you watch and use in the desktop's right panel (protocol 12).
//!
//! Each workspace has its own browser profile, kept on disk, so you sign in
//! to a site once per workspace and every session there finds you signed in.
//! The host starts the browser when something needs it and stops it when
//! nothing has for a while; the profile stays.
//!
//! The browser runs without a window. A client sees a tab by attaching to
//! it: the host sends its picture as frames (`browser.frame`: exact PNG ones while the page
//! is still or changes now and then, JPEG ones while it moves), at most
//! [`BROWSER_FRAMES_AHEAD`] past the last one the client acknowledged
//! (`browser.ack`), and newer frames replace ones not yet sent. A client
//! clicks and types with `browser.input`.
//!
//! The browser's traffic goes through the host's egress proxy with the
//! workspace's network settings, as a session's does: it reaches the hosts
//! the workspace allows and nothing on this computer or its network.
//!
//! A browser signed in to your accounts can act as you: every `browser.*`
//! method needs the admin capability, which only the local socket has.

use serde::{Deserialize, Serialize};

/// Frames the host sends past a client's last acknowledgement.
pub const BROWSER_FRAMES_AHEAD: u64 = 2;
/// Most tabs one workspace's browser keeps open; opening another closes the
/// least recently used tab an agent opened.
pub const MAX_BROWSER_TABS: usize = 12;
/// A tab's page size (CSS pixels) when nobody says otherwise.
pub const BROWSER_DEFAULT_SIZE: (u32, u32) = (1280, 800);
/// A tab's page size is kept within these.
pub const BROWSER_MIN_SIZE: u32 = 200;
pub const BROWSER_MAX_SIZE: u32 = 4096;
/// The most picture pixels per CSS pixel a tab is drawn at.
pub const BROWSER_MAX_SCALE: f32 = 3.0;
/// Most hosts a browser remembers being refused.
pub const BROWSER_BLOCKED_KEPT: usize = 8;

/// Whether this host can run a browser, and with what.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserSupport {
    pub available: bool,
    /// The browser it runs ("/usr/bin/chromium"), or why there is none.
    pub detail: String,
}

/// One workspace's browser.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserInfo {
    pub workspace_id: String,
    /// The browser is running (it starts when a tab opens).
    pub running: bool,
    /// Oldest first.
    pub tabs: Vec<BrowserTab>,
    /// Sites the browser wanted that the workspace's network rules don't include, newest
    /// first (`name`, or `name:port` off the web's own ports): the app asks whether to allow
    /// each. One leaves the list when the rules come to include it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<String>,
    /// It is open as a window of its own on the host's computer (`browser.window`), for
    /// sign-ins that need the browser's own prompts. Until that window closes there are no
    /// tabs here and agents can't use it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub window: bool,
    /// Why the browser could not start or stopped unexpectedly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserTab {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    /// The page is loading.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
    /// The session whose agent opened it (or whose page opened it, as a
    /// sign-in popup); none for a tab you opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The page's size in CSS pixels.
    pub width: u32,
    pub height: u32,
    /// Picture pixels per CSS pixel: 1 unless a display asked for more (`browser.resize`).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub scale: f32,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// The tab whose page opened this one (a link that opens a new tab, a sign-in popup).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opener_id: Option<String>,
    /// The site's icon: a small PNG, base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    /// The pointer the page wants where yours last was, as CSS names it ("pointer", "text",
    /// "grab"); none for the ordinary arrow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The page is asking something and waits for your answer (`browser.navigate` with
    /// `accept_dialog` or `dismiss_dialog`). Only in a tab of yours that someone watches: an
    /// agent's is answered yes at once, as nobody may be there to see it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<BrowserDialog>,
    /// Counts active passkey / WebAuthn prompts (`navigator.credentials.get` or `.create` with
    /// `publicKey` and non-conditional mediation) on the current page. Headless Chromium cannot
    /// show native passkey UI, so the desktop app surfaces an "Open in Window" banner whenever
    /// this increments. Resets to 0 when the main frame starts navigating.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub passkey_prompt: u64,
}

/// A page's `alert`, `confirm` or `prompt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserDialog {
    /// "alert", "confirm" or "prompt".
    pub kind: String,
    pub message: String,
    /// What a prompt starts with; accepting answers with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_text: Option<String>,
}

/// `browser.list` result.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserList {
    pub support: BrowserSupport,
    /// The workspaces whose browser runs or has tabs.
    pub browsers: Vec<BrowserInfo>,
}

/// `browser.open`: a new tab in a workspace's browser, started if need be.
/// Returns the [`BrowserTab`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserOpenParams {
    pub workspace_id: String,
    /// http(s) only; a blank page when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The display's pixels per point, as in [`BrowserResizeParams::scale`]; 1 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
}

/// `browser.window`: open a workspace's browser as an ordinary window on the host's own
/// computer, on the same profile and behind the same network rules. A passkey, a security
/// key or a phone's QR code is asked for by the browser itself, not by the page, so none of
/// it can show in a tab's picture. The browser here stops first (a profile runs in one
/// browser at a time) and can start again once the window is closed; what you signed in to
/// there is signed in here. Returns the [`BrowserInfo`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserWindowParams {
    pub workspace_id: String,
    /// The page to open it on (http(s) only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Where the asking app's own windows show ([`BROWSER_WINDOW_ENV`] names only): the
    /// host may run as a service that was never told of the desktop session.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String, String>,
}

/// The environment a `browser.window` may carry: what says which display and desktop
/// session a window belongs to, nothing else.
pub const BROWSER_WINDOW_ENV: &[&str] = &["WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP", "DBUS_SESSION_BUS_ADDRESS", "HYPRLAND_INSTANCE_SIGNATURE"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserTabRef {
    pub tab_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserWorkspaceRef {
    pub workspace_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BrowserAction {
    Back,
    Forward,
    Reload,
    Stop,
    /// Answer the page's dialog ([`BrowserTab::dialog`]): OK, or Cancel.
    AcceptDialog,
    DismissDialog,
}

/// `browser.navigate`: go to `url` (http or https; a bare host gets
/// https://), or do `action`. Exactly one of the two.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserNavigateParams {
    pub tab_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<BrowserAction>,
}

/// `browser.resize`: the page's size in CSS pixels.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserResizeParams {
    pub tab_id: String,
    pub width: u32,
    pub height: u32,
    /// The display's pixels per point (2 on a HiDPI screen), so the page is drawn and
    /// pictured that sharp; between 1 and [`BROWSER_MAX_SCALE`]. Left out, it stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// `browser.attach`: start getting a tab's picture on this connection, at
/// the page's own size (one picture pixel per CSS pixel).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserAttachParams {
    pub tab_id: String,
}

/// `browser.ack`: this connection has drawn the tab's frames up to `frame_id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserAckParams {
    pub tab_id: String,
    pub frame_id: u64,
}

/// Which modifier keys are held, as the page sees them.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrowserMods {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shift: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alt: bool,
    /// Command on macOS, the Windows or Super key elsewhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BrowserButton {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BrowserPointer {
    Down,
    Up,
    Move,
}

/// One thing you did to a tab. Positions are CSS pixels from the page's
/// top left.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrowserInput {
    Mouse {
        phase: BrowserPointer,
        x: f32,
        y: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        button: Option<BrowserButton>,
        /// 1 for a click, 2 for a double click.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clicks: Option<u32>,
        #[serde(default)]
        mods: BrowserMods,
    },
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        #[serde(default)]
        mods: BrowserMods,
    },
    /// A key pressed and let go: `key` is the web's name for it ("Enter",
    /// "ArrowLeft", "a"), `text` what it types, if anything.
    Key {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default)]
        mods: BrowserMods,
    },
    /// Text put in as a paste is.
    Text { text: String },
}

/// `browser.input`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserInputParams {
    pub tab_id: String,
    pub input: BrowserInput,
}

/// `browser.selection` result: the text selected in the page.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserSelection {
    pub text: String,
}

/// `browser.frame` notification: the latest picture of a tab this
/// connection attached to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserFrame {
    pub tab_id: String,
    /// Counts up per attachment; acknowledge it with `browser.ack`.
    pub frame_id: u64,
    /// Base64 JPEG while the page moves (scrolling, video), base64 PNG once it is still:
    /// tell them apart by their first bytes.
    pub data: String,
    /// The page's size in CSS pixels, which the picture shows all of.
    pub page_width: u32,
    pub page_height: u32,
}

/// `browser.changed` notification: a workspace's browser started or
/// stopped, or a tab opened, closed, loaded or changed address or title.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserChanged {
    pub browser: BrowserInfo,
}

/// The name a workspace's browser opens local files under: `http://files.localhost` and
/// the file's full path. Not a server anywhere: the browser's own proxy answers it, with
/// files in the workspace's folder and its sessions' folders only. The browser never opens
/// `file:` addresses, which could read anything on the computer.
pub const BROWSER_FILES_HOST: &str = "files.localhost";

/// The address a local file opens at (see [`BROWSER_FILES_HOST`]); `path` is absolute.
pub fn browser_file_url(path: &str) -> String {
    let mut out = format!("http://{BROWSER_FILES_HOST}");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The local file an address shows, if it is one of [`browser_file_url`]'s (query and
/// fragment left off): for showing the path instead of the address.
pub fn browser_file_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://")?.strip_prefix(BROWSER_FILES_HOST)?;
    let path = rest.split(['?', '#']).next()?;
    if !path.starts_with('/') {
        return None;
    }
    String::from_utf8(percent_decode(path)).ok()
}

/// `%41` to `A`; a `%` that isn't one stays.
pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h * 16 + l);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Turn what someone typed in an address bar into an http(s) URL, or say
/// why not. Agents and the panel go through this, so the browser never opens
/// `file:` addresses, `chrome://` pages or scripts. A local file (a full path, or a
/// `file://` address) becomes its [`browser_file_url`].
pub fn browser_url(input: &str) -> Result<String, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("no address".into());
    }
    if s == "about:blank" {
        return Ok(s.into());
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("file:") {
        // file:///home/x, file://localhost/home/x, file:/home/x
        let rest = &s[5..];
        let path = match rest.strip_prefix("//") {
            Some(r) => r.strip_prefix("localhost").unwrap_or(r),
            None => rest,
        };
        let path = path.split(['?', '#']).next().unwrap_or("");
        if !path.starts_with('/') {
            return Err("a file address needs the file's full path (file:///home/…)".into());
        }
        return String::from_utf8(percent_decode(path)).map(|p| browser_file_url(&p)).map_err(|_| "that file's name can't be read".into());
    }
    if s.starts_with('/') && !s.starts_with("//") {
        return Ok(browser_file_url(s));
    }
    let with_scheme = if lower.starts_with("http://") || lower.starts_with("https://") {
        s.to_string()
    } else {
        // "name:rest" is a scheme unless rest starts with a port ("localhost:3000/x").
        if let Some((scheme, rest)) = lower.split_once(':') {
            let port = rest.split(['/', '?', '#']).next().unwrap_or("");
            let is_port = !port.is_empty() && port.chars().all(|c| c.is_ascii_digit());
            let schemeish = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
            if schemeish && !is_port {
                return Err(format!("only web addresses (http, https) open in the browser, not {scheme}:"));
            }
        }
        let host = lower.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
        let local = host == "localhost" || host.ends_with(".localhost") || host.starts_with("127.");
        format!("{}://{s}", if local { "http" } else { "https" })
    };
    if with_scheme.contains(char::is_whitespace) {
        return Err("an address has no spaces".into());
    }
    let rest = with_scheme.split_once("://").map(|(_, r)| r).unwrap_or("");
    if rest.is_empty() || rest.starts_with('/') {
        return Err("the address has no host".into());
    }
    Ok(with_scheme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_become_web_urls() {
        assert_eq!(browser_url("https://example.com/a").unwrap(), "https://example.com/a");
        // Local files: a path or a file: address, opened under the files name.
        let page = "http://files.localhost/home/lin/My%20Site/index.html";
        assert_eq!(browser_url("/home/lin/My Site/index.html").unwrap(), page);
        assert_eq!(browser_url("file:///home/lin/My%20Site/index.html").unwrap(), page);
        assert_eq!(browser_url("file://localhost/home/lin/My%20Site/index.html#top").unwrap(), page);
        assert!(browser_url("file://server/share/x.html").is_err() && browser_url("file:x.html").is_err());
        assert_eq!(browser_file_path(&format!("{page}?v=2#top")).as_deref(), Some("/home/lin/My Site/index.html"));
        assert_eq!(browser_file_path(&browser_file_url("/tmp/100%/ü.html")).as_deref(), Some("/tmp/100%/ü.html"));
        assert_eq!((browser_file_path("https://files.localhost/x"), browser_file_path("http://files.localhost.evil.com/x"), browser_file_path("http://example.com/")), (None, None, None));
        assert_eq!(browser_url("  example.com ").unwrap(), "https://example.com");
        assert_eq!(browser_url("example.com:8443/x").unwrap(), "https://example.com:8443/x");
        assert_eq!(browser_url("localhost:3000").unwrap(), "http://localhost:3000");
        assert_eq!(browser_url("app.localhost:5173/login").unwrap(), "http://app.localhost:5173/login");
        assert_eq!(browser_url("HTTP://Example.com").unwrap(), "HTTP://Example.com");
        assert_eq!(browser_url("about:blank").unwrap(), "about:blank");
    }

    #[test]
    fn other_schemes_are_refused() {
        // A file: address is never opened as one: it becomes the files name, where only a
        // workspace's own folders are served (the host's proxy refuses this one).
        assert_eq!(browser_url("file:///etc/passwd").unwrap(), "http://files.localhost/etc/passwd");
        for bad in ["chrome://settings", "javascript:alert(1)", "view-source:https://a.com", "data:text/html,hi", "devtools://x", "", "https://", "http:///x", "a b.com"] {
            assert!(browser_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn input_reads_as_tagged_json() {
        let i: BrowserInput = serde_json::from_str(r#"{"type":"mouse","phase":"down","x":3,"y":4,"button":"left","clicks":1}"#).unwrap();
        assert_eq!(i, BrowserInput::Mouse { phase: BrowserPointer::Down, x: 3.0, y: 4.0, button: Some(BrowserButton::Left), clicks: Some(1), mods: BrowserMods::default() });
        let k = serde_json::to_value(BrowserInput::Key { key: "Enter".into(), text: Some("\r".into()), mods: BrowserMods { shift: true, ..Default::default() } }).unwrap();
        assert_eq!(k, serde_json::json!({"type": "key", "key": "Enter", "text": "\r", "mods": {"shift": true}}));
    }
}
