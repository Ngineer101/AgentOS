//! The right panel's Browser tab: the host's browser for a workspace, which agents drive and
//! you watch and use here. The host runs Chromium without a window and sends the tab on
//! screen as pictures (exact PNG while the page is still, JPEG while it moves); the bridge
//! decodes them straight into a [`rune::NativeSurface`] ([`Shown`]), and clicks, wheel and
//! keys go back as `browser.input`.
//!
//! The page is drawn at the display's own pixels and its picture shown pixel for pixel, as a
//! browser's window is: every tab on show is kept at the view's size and the display's
//! sharpness ([`App::browser_refit`]), and never stretched to fit ([`App::browser_placed`]).
//!
//! Tabs behave as a browser's do: they share the strip and shrink, the one beside a closed tab
//! takes its place, a page's new tab opens next to it and comes to the front, they reorder by
//! drag and close with a middle click, and the usual keys work (new tab, close, reopen, next).
//!
//! Each workspace has its own browser profile, so you sign in to a site once per workspace
//! and its sessions find you signed in. The panel shows the open session's workspace's
//! browser, and follows that session's agent to the tab it opens.
//!
//! A browser signed in to your accounts can act as you: the host gives it only to the app on
//! its own computer (the admin connection), like the terminal.

use crate::bridge::{BrowserCmd, Tag, ToHost};
use crate::commands::{label as keys, Cmd};
use crate::icons as ic;
use crate::look::Theme;
use crate::model::{App, Conn, PanelTab};
use crate::view::clip;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, Key, KeyEvent, TextEdit, TextStyle, Tx};
use rune_kit::shell::{TabItem, TabItemStatus, TabOrientation, TabOverflow, TabReorder, TabStrip, TabWords};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ---- frames -----------------------------------------------------------------------------

/// The tab on screen and its picture, shared with the bridge's frame decoder: frames of
/// any other tab are dropped there, undecoded.
#[derive(Clone, Default)]
pub struct Shown {
    state: Arc<Mutex<ShownState>>,
    pub surface: rune::NativeSurface,
}

#[derive(Default)]
struct ShownState {
    tab: Option<String>,
    /// The page's size in CSS pixels, as of the latest frame.
    page: Option<(u32, u32)>,
    /// The latest frame's own size, in its pixels.
    picture: Option<(u32, u32)>,
    frames: u64,
}

impl Shown {
    pub fn tab(&self) -> Option<String> {
        self.state.lock().unwrap().tab.clone()
    }

    /// Show `tab` from now on; its first frame replaces the last tab's picture.
    pub fn set_tab(&self, tab: Option<String>) {
        let mut st = self.state.lock().unwrap();
        if st.tab != tab {
            st.tab = tab;
            st.page = None;
            st.picture = None;
            self.surface.clear();
        }
    }

    pub fn page(&self) -> Option<(u32, u32)> {
        self.state.lock().unwrap().page
    }

    /// The latest picture's size in its own pixels.
    pub fn picture(&self) -> Option<(u32, u32)> {
        self.state.lock().unwrap().picture
    }

    /// How many frames have been drawn (tests).
    #[cfg(test)]
    pub fn frames(&self) -> u64 {
        self.state.lock().unwrap().frames
    }

    /// The bridge decoded a frame of `tab`: show it if that tab is still the one on screen.
    pub fn show(&self, tab: &str, frame_id: u64, width: u32, height: u32, bgra: Vec<u8>, page: (u32, u32)) -> bool {
        let mut st = self.state.lock().unwrap();
        if st.tab.as_deref() != Some(tab) {
            return false;
        }
        let frame = rune::native_surface::ByteFrame { width, height, format: rune::native_surface::Format::Bgra, color: Default::default(), planes: [bgra, vec![]] };
        if self.surface.push_bytes(frame, frame_id).is_err() {
            return false;
        }
        st.page = Some(page);
        st.picture = Some((width, height));
        st.frames += 1;
        true
    }
}

/// A JPEG as BGRA pixels, and its size.
pub fn decode_jpeg(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    use zune_core::bytestream::ZCursor;
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA).set_max_width(8192).set_max_height(8192);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts);
    let px = d.decode().ok()?;
    let (w, h) = d.dimensions()?;
    (px.len() == w * h * 4).then_some((w as u32, h as u32, px))
}

/// A frame's picture as BGRA pixels, and its size: a PNG (a page at rest) or a JPEG (a page
/// that moves).
pub fn decode_picture(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) { decode_png(data) } else { decode_jpeg(data) }
}

fn decode_png(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, mut px) = png_rgba(data)?;
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Some((w, h, px))
}

/// A PNG as RGBA pixels, and its size.
fn png_rgba(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut d = png::Decoder::new(data);
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().ok()?;
    let (w, h) = (r.info().width, r.info().height);
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let n = (w as usize) * (h as usize);
    let out = match info.color_type {
        png::ColorType::Rgba => {
            buf.truncate(n * 4);
            buf
        }
        png::ColorType::Rgb => buf.get(..n * 3)?.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::Grayscale => buf.get(..n)?.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.get(..n * 2)?.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Indexed => return None,
    };
    (out.len() == n * 4).then_some((w, h, out))
}

/// A site's icon as the host sends it (a small PNG, base64), ready to draw.
fn favicon_pixels(data: &str) -> Option<rune::Pixels> {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let (w, h, rgba) = png_rgba(&png).filter(|(w, h, _)| *w <= 256 && *h <= 256)?;
    let px = rune::Pixels::new();
    px.set(w, h, rgba);
    Some(px)
}

/// The pointer a page asks for, by its CSS name.
fn page_cursor(name: Option<&str>) -> rune::Cursor {
    use rune::Cursor as C;
    match name.unwrap_or("default") {
        "pointer" => C::Pointer,
        "text" | "vertical-text" => C::Text,
        "grab" => C::Grab,
        "grabbing" => C::Grabbing,
        "not-allowed" | "no-drop" => C::NotAllowed,
        "move" | "all-scroll" => C::Move,
        "col-resize" => C::ResizeColumn,
        "row-resize" => C::ResizeRow,
        "ew-resize" => C::ResizeEw,
        "ns-resize" => C::ResizeNs,
        "nwse-resize" => C::ResizeNwse,
        "nesw-resize" => C::ResizeNesw,
        "n-resize" => C::ResizeN,
        "e-resize" => C::ResizeE,
        "s-resize" => C::ResizeS,
        "w-resize" => C::ResizeW,
        "alias" => C::Alias,
        "copy" => C::Copy,
        "crosshair" => C::Crosshair,
        "cell" => C::Cell,
        "zoom-in" => C::ZoomIn,
        "zoom-out" => C::ZoomOut,
        "help" => C::Help,
        "progress" | "wait" => C::Progress,
        "none" => C::Hidden,
        _ => C::Default,
    }
}

/// Closed tabs kept for "reopen closed tab".
const CLOSED_KEPT: usize = 20;
/// A tab you closed is out of the strip at once; if the host still lists it this long after,
/// the close did not happen and it shows again.
const CLOSING_FOR: std::time::Duration = std::time::Duration::from_secs(3);

// ---- state ------------------------------------------------------------------------------

#[derive(Default)]
pub struct Browse {
    /// Whether the host can run a browser, once it said.
    pub support: Option<BrowserSupport>,
    /// `browser.list` is on its way.
    listing: bool,
    /// Each workspace's browser, as the host last described it.
    pub browsers: HashMap<String, BrowserInfo>,
    /// The tab shown for each workspace.
    pub chosen: HashMap<String, String>,
    /// The tab this connection gets frames of.
    pub attached: Option<String>,
    /// The address field.
    pub url: TextEdit,
    /// The tab and address last put in the field, so a page that moves on updates it.
    url_of: Option<(String, String)>,
    /// `browser.open` is on its way.
    pub opening: bool,
    /// The view's size in points, once laid out.
    pub view: Option<(f32, f32)>,
    /// The display's pixels per point, as of the view's last layout (0 before it).
    pub scale: f32,
    /// The size and sharpness last asked of the host for a tab: not asked again while the
    /// answer is on its way.
    fitted: Option<(String, u32, u32, f32)>,
    /// The tab strip's gestures (a drag to reorder, a closing tab's held width).
    pub tab_drag: rune_kit::shell::TabDragState,
    /// The strip's width in points, which the tabs share.
    strip_w: Option<f32>,
    /// Each workspace's tabs in the order you put them (the host lists them oldest first).
    order: HashMap<String, Vec<String>>,
    /// Tabs you closed that the host has yet to say are gone, and when.
    closing: HashMap<String, std::time::Instant>,
    /// The workspace and address of tabs you closed, newest last, for reopening.
    closed: Vec<(String, String)>,
    /// Each tab's site icon, decoded, with the data it was decoded from.
    icons: HashMap<String, (String, rune::Pixels)>,
    /// A mouse button is down in the view.
    pressed: bool,
    /// Tabs this connection could not attach to: not tried again until it reconnects.
    failed: std::collections::HashSet<String>,
    /// "Sign out everywhere" waits for its second press.
    pub confirm_clear: bool,
    /// Text to put on the clipboard on the next poll.
    pub copy_out: Option<String>,
    pub shown: Shown,
    /// What would have gone to the host, kept while there is no bridge (tests, snapshots).
    pub sent: Vec<BrowserCmd>,
    /// What you said about sites a browser was refused, by workspace.
    pub answers: HashMap<String, HashMap<String, SiteAnswer>>,
    /// The page that was showing when a workspace's browser went to a window of its own:
    /// opened here again once that window closes.
    pub reopen: HashMap<String, String>,
    /// Allow All: by workspace, the tab and the site it was showing when you said so. While
    /// that tab stays on that site, whatever it is refused is allowed without asking.
    pub allow_all: HashMap<String, (String, String)>,
    /// Refused sites already told of in a toast, by workspace and site.
    toasted: std::collections::HashSet<(String, String)>,
    /// Passkey prompt counts dismissed by the user, per tab id.
    passkey_dismissed: HashMap<String, u64>,
    /// The calls asking about sites made, kept while there is no bridge (tests).
    pub calls: Vec<(&'static str, serde_json::Value)>,
}

impl Browse {
    /// Drop cached favicons for browser tabs that are no longer open.
    pub fn prune_icons(&mut self) {
        let live: std::collections::HashSet<&str> = self.browsers.values().flat_map(|b| b.tabs.iter().map(|t| t.tab_id.as_str())).collect();
        self.icons.retain(|id, _| live.contains(id.as_str()));
    }
}

/// Your answer about a site the workspace's network rules don't include.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SiteAnswer {
    /// Allow: the host is adding it to the workspace's rules.
    Allowing,
    /// Don't Allow: not asked about again until you say so.
    Declined,
}

/// The site an address is on ("https://vercel.com/login" is on vercel.com); none for a
/// blank or internal page.
pub fn page_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = if host.starts_with('[') { host.split(']').next().map(|h| &h[1..])? } else { host.split(':').next()? };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// A refused site as the host lists it (`name`, or `name:port` off the web's own ports) as
/// a name and a port.
fn refused(entry: &str) -> (&str, u16) {
    match entry.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') => port.parse().map_or((entry, 443), |p| (name, p)),
        _ => (entry, 443),
    }
}

fn host_of(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or("")
}

fn tab_title(t: &BrowserTab) -> String {
    if !t.title.trim().is_empty() {
        return t.title.trim().to_string();
    }
    match host_of(&t.url) {
        "" | "blank" => "New Tab".into(),
        h => h.to_string(),
    }
}

impl App {
    /// Whether this connection may have the browser: only the host's own computer.
    pub fn browser_allowed(&self) -> bool {
        self.admin && self.info.as_ref().is_none_or(|i| i.protocol_version >= 12)
    }

    /// Where the browser panel is opened and closed: the open session, or the home screen
    /// (""). Notes, Automations and Memory have no browser of their own.
    pub fn browser_place(&self) -> Option<String> {
        match &self.screen {
            crate::model::Screen::Session(id) => Some(id.clone()),
            crate::model::Screen::Home => Some(String::new()),
            _ => None,
        }
    }

    /// The workspace whose browser the panel shows: the open session's, else the one picked
    /// for a new session, else Quick tasks.
    pub fn browser_ws(&self) -> String {
        if let Some(x) = self.current() {
            return x.workspace_id.clone();
        }
        self.new_ws.clone().filter(|w| self.workspace(w).is_some()).unwrap_or_else(|| QUICK_WORKSPACE_ID.to_string())
    }

    /// The tabs in the strip, in its order: a workspace's, as you arranged them, without
    /// the ones you just closed.
    pub fn browser_tabs_of(&self, ws: &str) -> Vec<&BrowserTab> {
        let Some(b) = self.web.browsers.get(ws) else { return vec![] };
        let order = self.web.order.get(ws).map(Vec::as_slice).unwrap_or_default();
        let place = |t: &BrowserTab| order.iter().position(|id| id == &t.tab_id).unwrap_or(usize::MAX);
        let mut tabs: Vec<&BrowserTab> = b.tabs.iter().filter(|t| !self.web.closing.get(&t.tab_id).is_some_and(|at| at.elapsed() < CLOSING_FOR)).collect();
        tabs.sort_by_key(|t| place(t));
        tabs
    }

    pub fn browser_tabs(&self) -> Vec<&BrowserTab> {
        self.browser_tabs_of(&self.browser_ws())
    }

    /// Keep the strip's order of `ws` in step with the host's list: a tab a page opened goes
    /// right after that page's, any other new one at the end.
    fn browser_order_sync(&mut self, ws: &str) {
        let tabs: Vec<(String, Option<String>)> = self.web.browsers.get(ws).map(|b| b.tabs.iter().map(|t| (t.tab_id.clone(), t.opener_id.clone())).collect()).unwrap_or_default();
        let order = self.web.order.entry(ws.to_string()).or_default();
        order.retain(|id| tabs.iter().any(|t| &t.0 == id));
        for (id, opener) in &tabs {
            if order.contains(id) {
                continue;
            }
            match opener.as_ref().and_then(|o| order.iter().position(|x| x == o)) {
                Some(i) => order.insert(i + 1, id.clone()),
                None => order.push(id.clone()),
            }
        }
        if order.is_empty() {
            self.web.order.remove(ws);
        }
        // Their sites' icons, decoded once each.
        let icons: Vec<(String, Option<String>)> = self.web.browsers.values().flat_map(|b| b.tabs.iter().map(|t| (t.tab_id.clone(), t.favicon.clone()))).collect();
        self.web.icons.retain(|id, (data, _)| icons.iter().any(|(t, f)| t == id && f.as_ref() == Some(data)));
        for (id, data) in icons {
            if let Some(data) = data.filter(|_| !self.web.icons.contains_key(&id)) {
                if let Some(px) = favicon_pixels(&data) {
                    self.web.icons.insert(id, (data, px));
                }
            }
        }
        let browsers = &self.web.browsers;
        self.web.closing.retain(|id, _| browsers.values().any(|b| b.tabs.iter().any(|t| &t.tab_id == id)));
        self.web.passkey_dismissed.retain(|id, _| browsers.values().any(|b| b.tabs.iter().any(|t| &t.tab_id == id && t.passkey_prompt > 0)));
    }

    /// The tab on show in the panel's browser.
    pub fn browser_tab(&self) -> Option<&BrowserTab> {
        let ws = self.browser_ws();
        let id = self.web.chosen.get(&ws)?;
        self.browser_tabs_of(&ws).into_iter().find(|t| &t.tab_id == id)
    }

    fn display_scale(&self) -> f32 {
        if self.web.scale.is_finite() && self.web.scale > 0.0 { self.web.scale.clamp(1.0, BROWSER_MAX_SCALE) } else { 1.0 }
    }

    /// Show or hide the Browser tab.
    pub fn toggle_browser(&mut self) -> bool {
        if self.panel_shown() == Some(PanelTab::Browser) {
            self.hide_panel();
            return false;
        }
        self.close_agent();
        self.show_panel(PanelTab::Browser);
        true
    }

    /// Keep the frames coming for the tab on screen, and only for it: run on every poll, so
    /// the panel closing, another tab, session or workspace, or a new connection all land here.
    pub fn browser_tick(&mut self) {
        let shown = self.panel_shown() == Some(PanelTab::Browser) && self.conn == Conn::Connected && self.browser_allowed();
        if shown && self.web.support.is_none() && !self.web.listing {
            self.web.listing = true;
            self.call(Tag::Browsers, m::BROWSER_LIST, json!({}));
        }
        let ws = self.browser_ws();
        self.choose_tab(&ws);
        let want = if shown { self.web.chosen.get(&ws).cloned() } else { None };
        if want != self.web.attached {
            if let Some(old) = self.web.attached.take() {
                self.call(Tag::Quiet, m::BROWSER_DETACH, json!({"tab_id": old}));
            }
            if let Some(new) = &want {
                self.call(Tag::BrowserAttached(new.clone()), m::BROWSER_ATTACH, json!({"tab_id": new}));
            }
            self.web.attached = want.clone();
            self.web.shown.set_tab(want);
            self.web.pressed = false;
        }
        if shown {
            self.browser_refit();
        }
        // The address field follows the page, unless you're typing in it.
        if !self.web.url.focused {
            let now = self.browser_tab().map(|t| (t.tab_id.clone(), t.url.clone()));
            if now != self.web.url_of {
                // A local file shows as its path, which is what you typed to open it.
                let shown_url = now.as_ref().map(|(_, u)| if u == "about:blank" { String::new() } else { browser_file_path(u).unwrap_or_else(|| u.clone()) }).unwrap_or_default();
                self.web.url = TextEdit::new(&shown_url);
                self.web.url_of = now;
            }
        }
    }

    /// Keep a tab chosen for `ws` while it has any: the one you picked, else the open
    /// session's newest, else the newest.
    fn choose_tab(&mut self, ws: &str) {
        if !self.web.browsers.contains_key(ws) {
            return;
        }
        let tabs: Vec<&BrowserTab> = self.browser_tabs_of(ws).into_iter().filter(|t| !self.web.failed.contains(&t.tab_id)).collect();
        if self.web.chosen.get(ws).is_some_and(|id| tabs.iter().any(|t| &t.tab_id == id)) {
            return;
        }
        let session = self.current().map(|x| x.session_id.clone());
        let pick = tabs.iter().rev().find(|t| t.session_id.is_some() && t.session_id == session).or(tabs.last()).map(|t| t.tab_id.clone());
        match pick {
            Some(id) => self.web.chosen.insert(ws.to_string(), id),
            None => self.web.chosen.remove(ws),
        };
    }

    /// `browser.list` answered.
    pub fn browsers_listed(&mut self, list: Result<BrowserList, String>) {
        self.web.listing = false;
        match list {
            Ok(l) => {
                self.web.support = Some(l.support);
                self.web.browsers = l.browsers.into_iter().map(|b| (b.workspace_id.clone(), b)).collect();
                for ws in self.web.browsers.keys().cloned().collect::<Vec<_>>() {
                    self.browser_order_sync(&ws);
                }
            }
            Err(e) => self.web.support = Some(BrowserSupport { available: false, detail: e }),
        }
    }

    /// `browser.changed`: a workspace's browser started or stopped, or a tab changed.
    pub fn browser_changed(&mut self, b: BrowserInfo) {
        let ws = b.workspace_id.clone();
        // The open session's agent opened a tab: the panel follows it there.
        let session = self.current().filter(|x| x.workspace_id == ws).map(|x| x.session_id.clone());
        let known: Vec<String> = self.web.browsers.get(&ws).map(|o| o.tabs.iter().map(|t| t.tab_id.clone()).collect()).unwrap_or_default();
        // So does a tab the page on show opened (a link that opens a new tab, a sign-in popup),
        // as a browser brings it to the front.
        let front = self.web.chosen.get(&ws).cloned();
        let follows = |t: &&BrowserTab| !known.contains(&t.tab_id) && ((t.session_id.is_some() && t.session_id == session) || (t.opener_id.is_some() && t.opener_id == front));
        if let Some(new) = b.tabs.iter().rev().find(follows) {
            self.web.chosen.insert(ws.clone(), new.tab_id.clone());
        }
        // Its window on the computer closed: the page that was here comes back, signed in.
        let was_window = self.web.browsers.get(&ws).is_some_and(|o| o.window);
        let back = if was_window && !b.window { self.web.reopen.remove(&ws) } else { None };
        if b.error.is_none() && !b.running && !b.window && b.tabs.is_empty() && b.blocked.is_empty() {
            self.web.browsers.remove(&ws);
        } else {
            self.web.browsers.insert(ws.clone(), b);
        }
        self.browser_order_sync(&ws);
        if let Some(url) = back.filter(|_| ws == self.browser_ws() && self.conn == Conn::Connected) {
            self.browser_new_tab(Some(url));
        }
        self.browser_allow_more(&ws);
        self.toast_browser_asks(&ws);
    }

    /// The sites `ws`'s browser was refused that its network rules still don't include,
    /// newest first, read as the host's proxy reads the rules (so a wildcard counts).
    fn browser_refused(&self, ws: &str) -> Vec<String> {
        let Some(w) = self.workspace(ws) else { return vec![] };
        if w.network.presets.contains(&NetworkPreset::Web) {
            return vec![];
        }
        let blocked = self.web.browsers.get(ws).map(|b| b.blocked.as_slice()).unwrap_or_default();
        blocked
            .iter()
            .filter(|e| {
                let (name, port) = refused(e);
                !w.network.names(name, port)
            })
            .cloned()
            .collect()
    }

    fn site_answer(&self, ws: &str, host: &str) -> Option<SiteAnswer> {
        self.web.answers.get(ws).and_then(|a| a.get(host)).copied()
    }

    /// The refused sites still to ask about.
    pub fn browser_asks(&self, ws: &str) -> Vec<String> {
        self.browser_refused(ws).into_iter().filter(|h| self.site_answer(ws, h).is_none()).collect()
    }

    /// The refused sites you said not to allow.
    pub fn browser_declined(&self, ws: &str) -> Vec<String> {
        self.browser_refused(ws).into_iter().filter(|h| self.site_answer(ws, h) == Some(SiteAnswer::Declined)).collect()
    }

    fn site_call(&mut self, tag: Tag, method: &'static str, params: serde_json::Value) {
        if self.bridge.is_some() {
            self.call(tag, method, params);
        } else {
            self.web.calls.push((method, params));
        }
    }

    /// Allow: the site joins the workspace's network rules (its agents' too), and the page
    /// is loaded again once the host has it.
    pub fn browser_allow(&mut self, host: &str) {
        let ws = self.browser_ws();
        self.web.answers.entry(ws.clone()).or_default().insert(host.to_string(), SiteAnswer::Allowing);
        self.site_call(Tag::BrowserSiteAllowed { workspace_id: ws.clone(), host: host.to_string() }, m::WORKSPACE_UPDATE, json!({"workspace_id": ws, "add_custom_host": host}));
    }

    /// Allow All: every site waiting, and from now on whatever this tab is refused while it
    /// stays on the site it shows (a page asks for its fonts, scripts and sign-in hosts a few
    /// at a time, each only after the last was allowed). Ends when the tab moves to another
    /// site or closes, or you press Stop.
    pub fn browser_allow_all(&mut self) {
        let ws = self.browser_ws();
        if let Some((tab, site)) = self.browser_tab().and_then(|t| Some((t.tab_id.clone(), page_host(&t.url)?))) {
            self.web.allow_all.insert(ws.clone(), (tab, site));
        }
        for h in self.browser_asks(&ws) {
            self.browser_allow(&h);
        }
    }

    pub fn browser_allow_all_stop(&mut self) {
        let ws = self.browser_ws();
        self.web.allow_all.remove(&ws);
    }

    /// The site whose asks are being allowed without asking in `ws`, while that still holds.
    pub fn browser_allowing_all(&self, ws: &str) -> Option<&str> {
        let (tab, site) = self.web.allow_all.get(ws)?;
        let t = self.web.browsers.get(ws)?.tabs.iter().find(|t| &t.tab_id == tab)?;
        // A page that is loading or failed may have no address yet: that is not leaving.
        page_host(&t.url).is_none_or(|h| &h == site).then_some(site.as_str())
    }

    /// After Allow All: allow what its tab has been refused since, or forget it once the tab
    /// has left the site.
    fn browser_allow_more(&mut self, ws: &str) {
        if !self.web.allow_all.contains_key(ws) {
            return;
        }
        if self.browser_allowing_all(ws).is_none() {
            self.web.allow_all.remove(ws);
            return;
        }
        if ws != self.browser_ws() {
            return;
        }
        for h in self.browser_asks(ws) {
            self.browser_allow(&h);
        }
    }

    /// Don't Allow: the site stays refused, and isn't asked about again until Ask Again.
    pub fn browser_decline(&mut self, host: &str) {
        let ws = self.browser_ws();
        self.web.answers.entry(ws).or_default().insert(host.to_string(), SiteAnswer::Declined);
    }

    /// Ask Again: the sites you declined are asked about once more.
    pub fn browser_ask_again(&mut self) {
        let ws = self.browser_ws();
        if let Some(a) = self.web.answers.get_mut(&ws) {
            a.retain(|_, v| *v != SiteAnswer::Declined);
        }
    }

    /// The host answered an Allow: with the workspace and its new rule, or why not.
    pub fn browser_site_allowed(&mut self, ws: &str, host: &str, r: Result<Workspace, String>) {
        if let Some(a) = self.web.answers.get_mut(ws) {
            a.remove(host);
        }
        match r {
            Ok(w) => {
                match self.workspaces.iter_mut().find(|x| x.workspace_id == w.workspace_id) {
                    Some(x) => *x = w,
                    None => self.refresh(crate::bridge::Refresh::Workspaces),
                }
                // The page that was refused it gets another go: once, after the last of
                // several allowed together.
                let waiting = self.web.answers.get(ws).is_some_and(|a| a.values().any(|v| *v == SiteAnswer::Allowing));
                if let Some(tab) = self.web.chosen.get(ws).cloned().filter(|_| !waiting) {
                    self.site_call(Tag::Action { what: "Reload the page".into(), refresh: crate::bridge::Refresh::None }, m::BROWSER_NAVIGATE, json!({"tab_id": tab, "action": BrowserAction::Reload}));
                }
            }
            Err(e) => self.error = Some(format!("Could not allow {host}: {e}")),
        }
    }

    /// A site newly refused while its bar is out of sight says so in a toast that opens the
    /// Browser tab. Each site once; another workspace's waits in its own browser.
    fn toast_browser_asks(&mut self, ws: &str) {
        let fresh: Vec<String> = self.browser_asks(ws).into_iter().filter(|h| !self.web.toasted.contains(&(ws.to_string(), h.clone()))).collect();
        if fresh.is_empty() || ws != self.browser_ws() {
            return;
        }
        self.web.toasted.extend(fresh.iter().map(|h| (ws.to_string(), h.clone())));
        if self.panel_shown() == Some(PanelTab::Browser) {
            return;
        }
        let name = self.workspace(ws).map(|w| w.name.clone()).unwrap_or_else(|| "This workspace".into());
        let text = match fresh.len() {
            1 => format!("{name}'s browser wants to reach {}", clip(&fresh[0], 60)),
            n => format!("{name}'s browser wants to reach {} and {} more", clip(&fresh[0], 60), n - 1),
        };
        self.push_toast(crate::model::ToastKind::Approval, text, Some(crate::model::ToastAction::ShowBrowser), std::time::Instant::now());
    }

    /// A new connection gets frames only for what it attaches to.
    pub fn browsers_reset(&mut self) {
        self.web.attached = None;
        self.web.support = None;
        self.web.listing = false;
        self.web.opening = false;
        self.web.failed.clear();
        self.web.fitted = None;
        self.web.closing.clear();
        self.web.passkey_dismissed.clear();
        self.web.sent.clear();
        self.web.shown.set_tab(None);
        // An Allow whose answer went with the old connection is asked about again.
        for a in self.web.answers.values_mut() {
            a.retain(|_, v| *v != SiteAnswer::Allowing);
        }
    }

    pub fn browser_attach_failed(&mut self, id: &str, why: &str) {
        // Not again by itself (it would fail again on every poll), and ask the host what it
        // has now. Said, with the host's reason: a tab that silently won't show looks broken,
        // and pressing the tab tries once more.
        // A tab that was closed while it was coming on show is no failure: nothing to say.
        let tab = self.web.browsers.values().flat_map(|b| b.tabs.iter()).find(|t| t.tab_id == id);
        let closed = tab.is_none() || self.web.closing.contains_key(id) || why.contains("no such tab") || why.contains("the tab is closed");
        if !closed {
            let name = tab.map(tab_title).unwrap_or_else(|| "the page".into());
            self.error = Some(format!("Could not show {}: {why}. Press its tab to try again.", clip(&name, 40)));
        }
        self.web.failed.insert(id.to_string());
        self.web.chosen.retain(|_, t| t != id);
        for b in self.web.browsers.values_mut() {
            b.tabs.retain(|t| t.tab_id != id);
        }
        if self.web.attached.as_deref() == Some(id) {
            self.web.attached = None;
            self.web.shown.set_tab(None);
        }
        if !self.web.listing {
            self.web.listing = true;
            self.call(Tag::Browsers, m::BROWSER_LIST, json!({}));
        }
    }

    /// The page's size for a new tab of yours: the view's, so the page fits the panel.
    fn view_size(&self) -> (u32, u32) {
        let (w, h) = self.web.view.unwrap_or((BROWSER_DEFAULT_SIZE.0 as f32, BROWSER_DEFAULT_SIZE.1 as f32));
        ((w.round() as u32).clamp(BROWSER_MIN_SIZE, BROWSER_MAX_SIZE), (h.round() as u32).clamp(BROWSER_MIN_SIZE, BROWSER_MAX_SIZE))
    }

    /// Return in the address field: go there in this tab, or in a new one if none is open.
    pub fn browser_go(&mut self) {
        let typed = self.web.url.text.trim().to_string();
        if typed.is_empty() {
            return;
        }
        // A local file by its path: "~" is this computer's home folder, the host's too
        // (the browser is only here on the host's own computer).
        let typed = match (typed.strip_prefix("~/"), std::env::var("HOME")) {
            (Some(rest), Ok(home)) if !home.is_empty() => format!("{}/{rest}", home.trim_end_matches('/')),
            _ => typed,
        };
        let url = match browser_url(&typed) {
            Ok(u) => u,
            Err(e) => {
                self.notice = Some(format!("Can't open that: {e}."));
                return;
            }
        };
        match self.browser_tab().map(|t| t.tab_id.clone()) {
            Some(id) => {
                self.act("Open the page", m::BROWSER_NAVIGATE, json!({"tab_id": id, "url": url}), crate::bridge::Refresh::None);
                self.web.url_of = None;
            }
            None => self.browser_new_tab(Some(url)),
        }
    }

    pub fn browser_new_tab(&mut self, url: Option<String>) {
        if self.web.opening {
            return;
        }
        let (w, h) = self.view_size();
        // As sharp as the display from its first picture.
        let mut p = json!({"workspace_id": self.browser_ws(), "width": w, "height": h, "scale": self.display_scale()});
        if let Some(u) = url {
            p["url"] = json!(u);
        }
        // A blank tab starts with an empty address field, as a browser's does, not the last
        // page's address (the field is not refilled from that page meanwhile).
        if p.get("url").is_none() {
            let focused = self.web.url.focused;
            self.web.url = TextEdit::new("");
            self.web.url.focused = focused;
            self.web.url_of = self.browser_tab().map(|t| (t.tab_id.clone(), t.url.clone()));
        }
        self.web.opening = true;
        self.call(Tag::BrowserOpened, m::BROWSER_OPEN, p);
    }

    /// `browser.open` answered.
    pub fn browser_opened(&mut self, r: Result<BrowserTab, String>) {
        self.web.opening = false;
        match r {
            Ok(t) => {
                let ws = self.browser_ws();
                let b = self.web.browsers.entry(ws.clone()).or_insert_with(|| BrowserInfo { workspace_id: ws.clone(), running: true, tabs: vec![], blocked: vec![], window: false, error: None });
                if !b.tabs.iter().any(|x| x.tab_id == t.tab_id) {
                    b.tabs.push(t.clone());
                }
                self.web.chosen.insert(ws.clone(), t.tab_id);
                self.web.url_of = None;
                self.browser_order_sync(&ws);
            }
            Err(e) => self.error = Some(format!("Could not open the browser: {e}")),
        }
    }

    pub fn select_browser_tab(&mut self, id: &str) {
        let ws = self.browser_ws();
        // Asked for by hand: a tab that could not be shown gets another go.
        self.web.failed.remove(id);
        self.web.chosen.insert(ws, id.to_string());
    }

    /// Close a tab: it leaves the strip at once, and if it was the one on show the tab to
    /// its right takes its place, else the one to its left, as in a browser.
    pub fn close_browser_tab(&mut self, id: &str) {
        let ws = self.web.browsers.iter().find(|(_, b)| b.tabs.iter().any(|t| t.tab_id == id)).map(|(ws, _)| ws.clone()).unwrap_or_else(|| self.browser_ws());
        let tabs: Vec<(String, String)> = self.browser_tabs_of(&ws).iter().map(|t| (t.tab_id.clone(), t.url.clone())).collect();
        if let Some(i) = tabs.iter().position(|t| t.0 == id) {
            if self.web.chosen.get(&ws).map(String::as_str) == Some(id) {
                match tabs.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| tabs.get(j))) {
                    Some(next) => self.web.chosen.insert(ws.clone(), next.0.clone()),
                    None => self.web.chosen.remove(&ws),
                };
            }
            if page_host(&tabs[i].1).is_some() {
                self.web.closed.push((ws.clone(), tabs[i].1.clone()));
                let over = self.web.closed.len().saturating_sub(CLOSED_KEPT);
                self.web.closed.drain(..over);
            }
            self.web.closing.insert(id.to_string(), std::time::Instant::now());
        }
        self.act("Close the tab", m::BROWSER_CLOSE_TAB, json!({"tab_id": id}), crate::bridge::Refresh::None);
    }

    /// Open the tab you closed last again (its address; the page starts afresh).
    pub fn browser_reopen(&mut self) {
        let ws = self.browser_ws();
        if let Some(i) = self.web.closed.iter().rposition(|c| c.0 == ws) {
            let (_, url) = self.web.closed.remove(i);
            self.browser_new_tab(Some(url));
        }
    }

    /// The next tab along the strip (`by` 1) or the one before (-1), round the ends.
    pub fn browser_cycle(&mut self, by: i32) {
        let ids: Vec<String> = self.browser_tabs().iter().map(|t| t.tab_id.clone()).collect();
        let Some(i) = self.browser_tab().and_then(|t| ids.iter().position(|id| id == &t.tab_id)) else { return };
        let next = (i as i32 + by).rem_euclid(ids.len() as i32) as usize;
        self.select_browser_tab(&ids[next]);
    }

    /// The `n`th tab of the strip, from 1; 9 is the last, as in a browser.
    pub fn browser_pick(&mut self, n: usize) {
        let ids: Vec<String> = self.browser_tabs().iter().map(|t| t.tab_id.clone()).collect();
        let id = if n >= 9 { ids.last() } else { ids.get(n.saturating_sub(1)) };
        if let Some(id) = id {
            self.select_browser_tab(&id.clone());
        }
    }

    /// A drag dropped tab `id` at place `to` of the strip.
    pub fn move_browser_tab(&mut self, id: &str, to: usize) {
        let ws = self.browser_ws();
        let mut ids: Vec<String> = self.browser_tabs_of(&ws).iter().map(|t| t.tab_id.clone()).collect();
        let Some(from) = ids.iter().position(|x| x == id) else { return };
        let moved = ids.remove(from);
        ids.insert(to.min(ids.len()), moved);
        self.web.order.insert(ws, ids);
    }

    /// The keys a browser's tabs answer to, from the page and from the address field (the
    /// window's keys send them here while that field has the keyboard): new tab, close,
    /// reopen, next and previous, and a tab by its number.
    pub fn browser_tab_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.key == Key::Tab && ev.mods.ctrl {
            self.browser_cycle(if ev.mods.shift { -1 } else { 1 });
            return true;
        }
        let Key::Command(c) = &ev.key else { return false };
        match c.to_ascii_lowercase() {
            't' if ev.mods.shift => self.browser_reopen(),
            't' => {
                self.browser_new_tab(None);
                tx.focus("browser-url", false);
            }
            'w' => match self.browser_tab().map(|t| t.tab_id.clone()) {
                Some(id) => self.close_browser_tab(&id),
                None => return false,
            },
            n @ '1'..='9' => self.browser_pick(n as usize - '0' as usize),
            _ => return false,
        }
        true
    }

    pub fn browser_action(&mut self, a: BrowserAction) {
        if let Some(id) = self.browser_tab().map(|t| t.tab_id.clone()) {
            self.act("Go", m::BROWSER_NAVIGATE, json!({"tab_id": id, "action": a}), crate::bridge::Refresh::None);
        }
    }

    /// "Sign Out Everywhere": the workspace's browser forgets every sign-in.
    pub fn browser_clear(&mut self) {
        self.web.confirm_clear = false;
        let ws = self.browser_ws();
        self.web.chosen.remove(&ws);
        self.act("Sign out of the browser", m::BROWSER_CLEAR, json!({"workspace_id": ws}), crate::bridge::Refresh::None);
    }

    /// Open the workspace's browser as a window on this computer, on the page showing: the
    /// browser's own prompts (a passkey, a security key, a phone's QR code) can't show in a
    /// tab's picture. The host is told where this app's windows show, which a service may
    /// not know.
    pub fn browser_open_window(&mut self) {
        let ws = self.browser_ws();
        let url = self.browser_tab().map(|t| t.url.clone()).filter(|u| page_host(u).is_some());
        match &url {
            Some(u) => self.web.reopen.insert(ws.clone(), u.clone()),
            None => self.web.reopen.remove(&ws),
        };
        let env: serde_json::Map<String, serde_json::Value> = BROWSER_WINDOW_ENV.iter().filter_map(|k| Some((k.to_string(), json!(std::env::var(k).ok()?)))).collect();
        let mut p = json!({"workspace_id": ws, "env": env});
        if let Some(u) = url {
            p["url"] = json!(u);
        }
        self.web.chosen.remove(&ws);
        self.site_call(Tag::Action { what: "Open the browser's window".into(), refresh: crate::bridge::Refresh::None }, m::BROWSER_WINDOW, p);
    }

    /// Whether `tab` asked for a passkey that the user hasn't dismissed yet.
    pub fn browser_passkey_waiting(&self, tab: &BrowserTab) -> bool {
        tab.passkey_prompt > self.web.passkey_dismissed.get(&tab.tab_id).copied().unwrap_or(0)
    }

    /// Hide the passkey banner for `tab` until the page asks for a passkey again.
    pub fn browser_dismiss_passkey(&mut self, tab_id: &str, count: u64) {
        self.web.passkey_dismissed.insert(tab_id.to_string(), count);
    }

    /// Close that window from here (closing it there does the same).
    pub fn browser_close_window(&mut self) {
        let ws = self.browser_ws();
        self.site_call(Tag::Action { what: "Close the browser's window".into(), refresh: crate::bridge::Refresh::None }, m::BROWSER_STOP, json!({"workspace_id": ws}));
    }

    fn browser_send(&mut self, cmd: BrowserCmd) {
        match &self.bridge {
            Some(b) => b.send(ToHost::Browser(cmd)),
            None => self.web.sent.push(cmd),
        }
    }

    fn browser_input(&mut self, input: BrowserInput) {
        if self.conn != Conn::Connected {
            return;
        }
        if let Some(tab) = self.web.attached.clone() {
            self.browser_send(BrowserCmd::Input { tab, input });
        }
    }

    /// The view was laid out `w` by `h` points on a display with `scale` pixels to the point.
    pub fn browser_fit(&mut self, w: f32, h: f32, scale: f32) {
        self.web.view = Some((w, h));
        self.web.scale = if scale.is_finite() { scale.clamp(1.0, BROWSER_MAX_SCALE) } else { 1.0 };
        self.browser_refit();
    }

    /// Keep the tab on show drawn for this view: run when the view is laid out and on every
    /// poll, so a tab just opened, switched to or opened by a page is fitted too, not only the
    /// one that was there when the panel last changed size.
    ///
    /// A tab of yours takes the view's size and the display's sharpness: the page is drawn
    /// (and its picture sent) at the screen's own pixels instead of being stretched. An agent's
    /// keeps the size the agent works at, and is drawn as sharp as it is shown here (in steps,
    /// so dragging the panel's edge doesn't redraw it at every point).
    pub fn browser_refit(&mut self) {
        let Some((vw, vh)) = self.web.view else { return };
        if self.conn != Conn::Connected {
            return;
        }
        let k = self.display_scale();
        let size = self.view_size();
        let Some(t) = self.browser_tab() else { return };
        let want = if t.session_id.is_some() {
            let shown = (vw * k / t.width.max(1) as f32).min(vh * k / t.height.max(1) as f32);
            (t.width, t.height, ((shown * 4.0).ceil() / 4.0).clamp(1.0, BROWSER_MAX_SCALE))
        } else {
            (size.0, size.1, k)
        };
        if t.width.abs_diff(want.0) < 2 && t.height.abs_diff(want.1) < 2 && (t.scale - want.2).abs() < 0.01 {
            return;
        }
        let asked = (t.tab_id.clone(), want.0, want.1, want.2);
        if self.web.fitted.as_ref() == Some(&asked) {
            return;
        }
        self.web.fitted = Some(asked.clone());
        self.browser_send(BrowserCmd::Resize { tab: asked.0, width: asked.1, height: asked.2, scale: asked.3 });
    }

    /// Where the page's picture is drawn in the view, in points: left, top, width, height.
    ///
    /// A tab of yours was drawn for this view at the display's own pixels, so its picture goes
    /// pixel for pixel from the top left and is never stretched: stretching it by even one
    /// pixel softens all of it. While the panel changes size the page keeps its own until the
    /// new picture comes, as a browser's does. An agent's tab, which has a size of its own, is
    /// fitted and centred.
    pub fn browser_placed(&self) -> Option<[f32; 4]> {
        let (vw, vh) = self.web.view?;
        let t = self.browser_tab();
        let (pw, ph) = self.web.shown.page().or_else(|| t.map(|t| (t.width, t.height)))?;
        let (pw, ph) = (pw as f32, ph as f32);
        if pw < 1.0 || ph < 1.0 {
            return None;
        }
        let k = self.display_scale();
        if let (Some((fw, fh)), Some(t)) = (self.web.shown.picture(), t) {
            let (fw, fh) = (fw as f32, fh as f32);
            let made_for_here = t.session_id.is_none() && (t.scale - k).abs() < 0.01 && (fw - pw * k).abs() < 2.5 && (fh - ph * k).abs() < 2.5;
            if made_for_here {
                return Some([0.0, 0.0, fw / k, fh / k]);
            }
        }
        let fit = (vw / pw).min(vh / ph);
        Some([(vw - pw * fit) / 2.0, (vh - ph * fit) / 2.0, pw * fit, ph * fit])
    }

    /// A point in the view, in the page's CSS pixels, and the view's points per CSS pixel.
    pub fn browser_point(&self, x: f32, y: f32) -> Option<(f32, f32, f32)> {
        let [ox, oy, w, h] = self.browser_placed()?;
        let (pw, ph) = self.web.shown.page().or_else(|| self.browser_tab().map(|t| (t.width, t.height)))?;
        let (pw, ph) = (pw as f32, ph as f32);
        let scale = w / pw;
        let (px, py) = ((x - ox) / scale, (y - oy) / (h / ph));
        (px >= 0.0 && py >= 0.0 && px <= pw && py <= ph).then_some((px, py, scale))
    }

    pub fn browser_drag(&mut self, d: &rune::Drag, tx: &mut Tx) {
        let Some((x, y, _)) = self.browser_point(d.x, d.y).or_else(|| self.web.pressed.then(|| self.browser_point_clamped(d.x, d.y)).flatten()) else { return };
        let phase = match d.phase {
            rune::Phase::Down => {
                tx.focus("browser-view", false);
                self.web.pressed = true;
                BrowserPointer::Down
            }
            rune::Phase::Move => BrowserPointer::Move,
            rune::Phase::Up => {
                self.web.pressed = false;
                BrowserPointer::Up
            }
        };
        self.browser_input(BrowserInput::Mouse { phase, x, y, button: Some(BrowserButton::Left), clicks: Some(d.clicks.max(1)), mods: BrowserMods::default() });
    }

    /// A drag that leaves the picture keeps going at its edge.
    fn browser_point_clamped(&self, x: f32, y: f32) -> Option<(f32, f32, f32)> {
        let (vw, vh) = self.web.view?;
        self.browser_point(x.clamp(0.0, vw), y.clamp(0.0, vh)).or_else(|| {
            let (pw, ph) = self.web.shown.page()?;
            Some((x.clamp(0.0, pw as f32), y.clamp(0.0, ph as f32), 1.0))
        })
    }

    pub fn browser_hover(&mut self, x: f32, y: f32) {
        if self.web.pressed {
            return;
        }
        if let Some((x, y, _)) = self.browser_point(x, y) {
            self.browser_input(BrowserInput::Mouse { phase: BrowserPointer::Move, x, y, button: None, clicks: None, mods: BrowserMods::default() });
        }
    }

    pub fn browser_right_click(&mut self, x: f32, y: f32) {
        if let Some((x, y, _)) = self.browser_point(x, y) {
            for phase in [BrowserPointer::Down, BrowserPointer::Up] {
                self.browser_input(BrowserInput::Mouse { phase, x, y, button: Some(BrowserButton::Right), clicks: Some(1), mods: BrowserMods::default() });
            }
        }
    }

    pub fn browser_wheel(&mut self, e: &rune::WheelEvent) {
        let Some((x, y, scale)) = self.browser_point(e.x, e.y) else { return };
        // The wheel moves content with the fingers; the page scrolls the other way, in its pixels.
        let mods = BrowserMods { shift: e.mods.shift, ctrl: e.mods.ctrl, alt: e.mods.alt, meta: e.mods.logo };
        self.browser_input(BrowserInput::Wheel { x, y, dx: -e.dx / scale, dy: -e.dy / scale, mods });
    }

    pub fn browser_paste(&mut self, text: &str) {
        if !text.is_empty() {
            self.browser_input(BrowserInput::Text { text: text.to_string() });
        }
    }

    /// `browser.selection` answered: copy it.
    pub fn browser_copied(&mut self, text: String) {
        if !text.is_empty() {
            self.web.copy_out = Some(text);
        }
    }

    /// A key while the page has the keyboard. False for one that isn't the page's.
    pub fn browser_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let mac = self.look.mac();
        // The panel's own keys work from inside it.
        for cmd in [Cmd::ToggleBrowser, Cmd::ToggleTerminal] {
            if crate::commands::matches(self.look, cmd, ev, tx) {
                return false;
            }
        }
        if self.browser_tab_key(ev, tx) {
            return true;
        }
        // The page is asking something: Return says OK, Escape Cancel, nothing else gets through.
        if self.browser_tab().is_some_and(|t| t.dialog.is_some()) {
            match ev.key {
                Key::Enter => self.browser_action(BrowserAction::AcceptDialog),
                Key::Escape => self.browser_action(BrowserAction::DismissDialog),
                _ => {}
            }
            return true;
        }
        let mods = BrowserMods { shift: ev.mods.shift, ctrl: ev.mods.ctrl, alt: ev.mods.alt, meta: ev.mods.logo };
        if let Key::Command(c) = &ev.key {
            let c = c.to_ascii_lowercase();
            match c {
                'c' | 'x' => {
                    if let Some(id) = self.web.attached.clone() {
                        self.call(Tag::BrowserCopied, m::BROWSER_SELECTION, json!({"tab_id": id}));
                    }
                    return true;
                }
                'v' => {
                    tx.read_clipboard(|s: &mut App, content, _| s.browser_paste(content.text()));
                    return true;
                }
                'l' => {
                    tx.focus("browser-url", false);
                    return true;
                }
                'r' => {
                    self.browser_action(BrowserAction::Reload);
                    return true;
                }
                '[' => {
                    self.browser_action(BrowserAction::Back);
                    return true;
                }
                ']' => {
                    self.browser_action(BrowserAction::Forward);
                    return true;
                }
                // Editing keys are the page's; every other shortcut stays the app's.
                'a' | 'z' | 'y' => {
                    let mods = BrowserMods { ctrl: !mac || mods.ctrl, meta: mac, ..mods };
                    self.browser_input(BrowserInput::Key { key: c.to_string(), text: None, mods });
                    return true;
                }
                _ => return false,
            }
        }
        let named = |k: &Key| -> Option<String> {
            Some(
                match k {
                    Key::Enter => "Enter",
                    Key::Backspace => "Backspace",
                    Key::Delete => "Delete",
                    Key::Left => "ArrowLeft",
                    Key::Right => "ArrowRight",
                    Key::Up => "ArrowUp",
                    Key::Down => "ArrowDown",
                    Key::Home => "Home",
                    Key::End => "End",
                    Key::PageUp => "PageUp",
                    Key::PageDown => "PageDown",
                    Key::Insert => "Insert",
                    Key::Escape => "Escape",
                    Key::Tab => "Tab",
                    Key::Function(n) => return Some(format!("F{n}")),
                    _ => return None,
                }
                .to_string(),
            )
        };
        if ev.key == Key::Function(5) {
            self.browser_action(BrowserAction::Reload);
            return true;
        }
        match &ev.key {
            Key::Text(t) if t.chars().count() == 1 => self.browser_input(BrowserInput::Key { key: t.clone(), text: Some(t.clone()), mods }),
            Key::Text(t) => self.browser_input(BrowserInput::Text { text: t.clone() }),
            k => match named(k) {
                Some(key) => self.browser_input(BrowserInput::Key { key, text: None, mods }),
                None => return false,
            },
        }
        true
    }
}

// ---- view -------------------------------------------------------------------------------

/// The Browser tab: the workspace's tabs as a strip, an address bar, and the page.
pub fn body(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let bg = t.content;
    let note = |msg: &str| col().key("browser-note").w_full().grow(1.0).center().px(24.0).gap(8.0).child(text(msg.to_string()).font(t.font_small()).color(t.text2).wrap_anywhere().align(rune::Align::Center));
    let frame = |child: El| col().key("browser-body").w_full().grow(1.0).min_h(0.0).fill(bg).child(child);
    if !s.browser_allowed() {
        let msg = if s.admin { "This host is too old for the browser. Update it to use one here." } else { "The browser is signed in to your accounts on the host. It opens in the app on the host's own computer, not on a paired one." };
        return frame(note(msg));
    }
    if s.conn != Conn::Connected {
        return frame(note("Not connected to the host."));
    }
    match &s.web.support {
        None => return frame(note("Looking for a browser…")),
        Some(sup) if !sup.available => return frame(note(&sup.detail)),
        _ => {}
    }
    let ws = s.browser_ws();
    let ws_name = s.workspace(&ws).map(|w| w.name.clone()).unwrap_or_else(|| "this workspace".into());
    let info = s.web.browsers.get(&ws);
    let tab = s.browser_tab();

    // The tabs, as a browser's: they share the strip and shrink as more open, the one on
    // show stands out, a loading one spins, they reorder by drag and close with their button
    // or a middle click, and "+" for another follows the last.
    let k = t.kit();
    let tabs = s.browser_tabs();
    let new = t.icon_button(&ic::PLUS, if mac { 12.0 } else { 14.0 }, &format!("New Tab ({})", if mac { "⌘T" } else { "Ctrl+T" }), |s: &mut App, tx: &mut Tx| {
        s.browser_new_tab(None);
        tx.focus("browser-url", false);
    });
    let items = tabs.iter().map(|x| {
        let title = tab_title(x);
        let who = x.session_id.as_deref().and_then(|id| s.session(id)).and_then(|ss| ss.title.clone()).map(|t| format!(" (opened by {t})")).unwrap_or_default();
        let help = format!("{title} — {}{who}", browser_file_path(&x.url).unwrap_or_else(|| x.url.clone()));
        // The site's own icon, as a browser's tab shows; an agent's tab without one a bolt.
        let item = TabItem::new(x.tab_id.clone(), title).icon(if x.session_id.is_some() { &ic::BOLT } else { &ic::GLOBE });
        let item = match s.web.icons.get(&x.tab_id) {
            Some((_, px)) => item.avatar(el().size(16.0, 16.0).radius(3.0).pixels(px)),
            None => item,
        };
        item.status(x.loading.then_some(TabItemStatus::Busy))
            .decorate(move |el: El, _| el.help(help))
    });
    let tab_strip = TabStrip::new("browser-tabs", TabOrientation::Horizontal)
        .tabs(items)
        .active(tab.map(|x| x.tab_id.as_str()))
        .viewport_width(s.web.strip_w)
        .overflow(TabOverflow::ShrinkThenScroll { min_width: 36.0, max_width: 200.0, pinned_width: 36.0, fade_width: 24.0 })
        .drag_state(&s.web.tab_drag, |s: &mut App| &mut s.web.tab_drag)
        .trailing_action(new.key("browser-new"))
        .fill(bg)
        .words(TabWords { close: "Close Tab", busy: "Loading", ..TabWords::default() })
        .label("Browser tabs")
        .on_select(|s: &mut App, id: &str, _: &mut Tx| s.select_browser_tab(id))
        .on_close(|s: &mut App, id: &str, _: &mut Tx| s.close_browser_tab(id))
        .on_reorder(|s: &mut App, r: TabReorder, _: &mut Tx| s.move_browser_tab(&r.id, r.to))
        .build(&k);
    let mut strip = row().key("browser-strip").w_full().px(8.0).pt(6.0).pb(4.0).center_y().on_layout(|s: &mut App, r: [f32; 4]| s.web.strip_w = Some((r[2] - 16.0).max(0.0))).child(tab_strip);
    if mac {
        strip = strip.border_sides([0.0, 0.0, 0.5, 0.0], t.sep);
    }

    // Back, forward, reload (or stop), and the address.
    let (back, fwd, loading) = tab.map(|x| (x.can_go_back, x.can_go_forward, x.loading)).unwrap_or_default();
    let nav = |i: &'static rune::Icon, label: &str, on: bool, a: BrowserAction, key: &str| {
        t.icon_button(i, if mac { 12.0 } else { 14.0 }, label, move |s: &mut App, _: &mut Tx| s.browser_action(a)).key(key.to_string()).disabled(!on).opacity(if on { 1.0 } else { 0.4 })
    };
    let field = omnibox(s, t, tab, &ws_name);
    let bar = row()
        .key("browser-bar")
        .w_full()
        .gap(2.0)
        .px(6.0)
        .pb(6.0)
        .center_y()
        .child(nav(&ic::CHEVRON_L, "Back", back, BrowserAction::Back, "browser-back"))
        .child(nav(&ic::CHEVRON_R, "Forward", fwd, BrowserAction::Forward, "browser-forward"))
        .child(if loading { nav(&ic::CLOSE, "Stop", true, BrowserAction::Stop, "browser-stop") } else { nav(&ic::REFRESH, "Reload", tab.is_some(), BrowserAction::Reload, "browser-reload") })
        .child(row().grow(1.0).min_w(0.0).pl(4.0).child(field));

    let page = match tab {
        None if info.is_some_and(|b| b.window) => note(&format!(
            "{ws_name}'s browser is open in a window of its own, for sign-ins the browser itself asks about: a passkey, a security key, a phone. Sign in there, then close that window. The page comes back here signed in, and agents can use the browser again."
        ))
        .child(t.icon_act(&ic::CLOSE, "Close the browser window", |s| s.browser_close_window()).key("browser-window-close")),
        None => {
            let msg = if s.web.opening {
                "Opening…".to_string()
            } else if info.is_some_and(|b| !b.tabs.is_empty()) {
                "This page could not be shown. Press its tab to try again.".to_string()
            } else {
                format!("The browser for {ws_name}. Type an address to open a page. Sign in to sites here once: agents in this workspace's sessions use the same browser, signed in as you.")
            };
            note(&msg)
        }
        Some(x) => {
            let waiting = s.web.shown.page().is_none();
            let label = format!("Web page: {}", tab_title(x));
            // The picture has its own place in the view (`browser_placed`): pixel for pixel
            // for a tab of yours, fitted for an agent's.
            let picture = s.browser_placed().map(|[x, y, w, h]| el().key("browser-picture").absolute(x, y).size(w, h).native_surface(&s.web.shown.surface, rune::SurfaceFit::Fill));
            let mut v = col()
                .key("browser-view")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .center()
                .clip_rounded(0.0)
                .fill(Color::BLACK.alpha(0.25))
                .children(picture)
                .role("group")
                .label(label)
                .cursor(page_cursor(x.cursor.as_deref()))
                .focusable(true)
                .on_key(|s: &mut App, ev: &KeyEvent, tx: &mut Tx| s.browser_key(ev, tx))
                .on_drag(|s: &mut App, d: &mut rune::Drag, tx: &mut Tx| s.browser_drag(d, tx))
                .on_pointer_move_local(|s: &mut App, p: rune::PointerEvent, _: &mut Tx| s.browser_hover(p.x, p.y))
                .on_secondary_press_local(|s: &mut App, p: rune::PointerEvent, _: &mut Tx| s.browser_right_click(p.x, p.y))
                .on_wheel(|s: &mut App, e: rune::WheelEvent, _: &mut Tx| {
                    s.browser_wheel(&e);
                    true
                })
                .on_layout_tx(|s: &mut App, r: [f32; 4], tx: &mut Tx| s.browser_fit(r[2], r[3], tx.scale()));
            if waiting {
                v = v.child(text(if x.loading { "Loading…" } else { "Waiting for the page…" }).font(t.font_small()).color(t.text2));
            }
            v
        }
    };

    let mut body = col().key("browser-body").w_full().grow(1.0).min_h(0.0).fill(bg).child(strip).child(bar);
    // A site the workspace's network rules don't include: asked about here, where it was
    // wanted, newest first and one at a time.
    let asks = s.browser_asks(&ws);
    if let Some(host) = asks.first() {
        body = body.child(ask_bar(t, host, &ws_name, asks.len() - 1));
    }
    // The page's own question (alert, confirm, prompt): it waits for the answer.
    if let Some((x, d)) = tab.and_then(|x| Some((x, x.dialog.as_ref()?))) {
        body = body.child(dialog_bar(t, x, d));
    }
    // The page asked for a passkey or security key: headless Chromium cannot show native
    // passkey prompts, so offer to pop this page out into a real browser window.
    if let Some(x) = tab.filter(|x| !info.is_some_and(|b| b.window) && s.browser_passkey_waiting(x)) {
        body = body.child(passkey_bar(t, x));
    }
    if let Some(site) = s.browser_allowing_all(&ws) {
        body = body.child(
            row()
                .key("browser-allowing-all")
                .w_full()
                .px(12.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                .child(text(format!("Allowing every site {} asks for, in {ws_name}.", clip(site, 40))).font(t.font_small()).color(t.text2).truncate().grow(1.0).min_w(0.0))
                .child(t.icon_act(&ic::STOP, "Stop allowing everything", |s| s.browser_allow_all_stop()).key("browser-allow-all-stop")),
        );
    }
    body = body.child(page);
    // What the workspace's network settings refused, and why the browser isn't running.
    let foot = |key: &str, child: El| row().key(key.to_string()).w_full().px(12.0).py(6.0).gap(8.0).center_y().border_sides([0.5, 0.0, 0.0, 0.0], t.sep).child(child);
    if let Some(e) = info.and_then(|b| b.error.as_ref()) {
        body = body.child(foot("browser-error", text(e.clone()).font(t.font_small()).color(t.danger).wrap_anywhere().grow(1.0).min_w(0.0)));
    }
    let declined = s.browser_declined(&ws);
    if !declined.is_empty() {
        let hosts = declined.iter().take(4).map(|h| clip(h, 40)).collect::<Vec<_>>().join(", ");
        let more = if declined.len() > 4 { format!(" and {} more", declined.len() - 4) } else { String::new() };
        body = body.child(foot(
            "browser-declined",
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text(format!("Not allowed in {ws_name}: {hosts}{more}")).font(t.font_small()).color(t.text2).truncate().grow(1.0).min_w(0.0))
                .child(t.icon_act(&ic::REFRESH, "Ask again", |s| s.browser_ask_again()).key("browser-ask-again")),
        ));
    }
    if let Some(x) = tab.filter(|x| x.session_id.is_some()) {
        let who = x.session_id.as_deref().and_then(|id| s.session(id)).map(|ss| ss.title.clone().unwrap_or_default()).filter(|t| !t.is_empty()).unwrap_or_else(|| "an agent".into());
        body = body.child(foot("browser-owner", text(format!("Opened by {}", clip(&who, 60))).font(t.font_small()).color(t.text2).truncate().grow(1.0).min_w(0.0)));
    }
    let clear = if s.web.confirm_clear {
        row()
            .gap(6.0)
            .center_y()
            .child(text(format!("Sign out of every site in {ws_name}'s browser?")).font(t.font_small()).color(t.text).wrap_anywhere().grow(1.0).min_w(0.0))
            .child(t.small_button_danger("Sign Out", |s| s.browser_clear()).key("browser-clear-confirm"))
            .child(t.small_button("Cancel", |s| s.web.confirm_clear = false))
    } else {
        row()
            .gap(6.0)
            .center_y()
            .child(text(format!("Sign-ins are kept for {ws_name}.")).font(t.font_small()).color(t.text3).truncate().grow(1.0).min_w(0.0))
            .child(
                t.small_button("Open in Window", |s| s.browser_open_window())
                    .key("browser-window")
                    .help("Open in a browser window (for passkeys and security keys)")
                    .disabled(info.is_some_and(|b| b.window)),
            )
            .child(t.icon_act(&ic::SIGN_OUT, "Sign out everywhere…", |s| s.web.confirm_clear = true).key("browser-clear"))
    };
    body.child(foot("browser-foot", clear.w_full()))
}

/// "Allow fonts.example.com in relay?": a site the browser was refused, with what allowing it
/// means, Don't Allow and Allow. `more` others wait behind it.
fn ask_bar(t: &Theme, host: &str, ws_name: &str, more: usize) -> El {
    let mac = t.mac();
    let mut why = format!("{ws_name}'s network rules don't include it. Allowing adds it to them, for this workspace's agents too.");
    match more {
        0 => {}
        1 => why.push_str(" 1 more site is waiting."),
        n => why.push_str(&format!(" {n} more sites are waiting.")),
    }
    let (allow, deny) = (host.to_string(), host.to_string());
    let mut bar = row()
        .key("browser-ask")
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .px(12.0)
        .py(if mac { 8.0 } else { 10.0 })
        .center_y()
        .fill(t.warn_tint)
        .role("group")
        .label(format!("Allow {host} in {ws_name}?"))
        .child(icon(&ic::GLOBE, 15.0).color(t.warn))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(format!("Allow {host} in {ws_name}?")).font(TextStyle::new(t.fs, crate::look::MEDIUM)).color(t.text).wrap_anywhere())
                .child(t.small(why).wrap_anywhere()),
        )
        .child(t.small_button("Don't Allow", move |s| s.browser_decline(&deny)).key("browser-deny"))
        .child(t.small_button("Allow All", |s| s.browser_allow_all()).key("browser-allow-all"))
        .child(t.small_button("Allow", move |s| s.browser_allow(&allow)).key("browser-allow"));
    if mac {
        bar = bar.border_sides([0.0, 0.0, 0.5, 0.0], t.warn_border);
    }
    bar
}

/// The address field, as a browser's: a pill with the site's standing before the address (a
/// lock for an encrypted page, a note for one that is not, a page for a local file).
fn omnibox(s: &App, t: &Theme, tab: Option<&BrowserTab>, ws_name: &str) -> El {
    let mac = t.mac();
    let edit = &s.web.url;
    let hint = format!("Enter an address ({ws_name})");
    let style = TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round());
    let input = rune::text_input(edit, style)
        .single_line()
        .label(hint.clone())
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder(hint, t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.web.url)
        .on_submit(|s: &mut App, tx: &mut Tx| {
            s.browser_go();
            tx.focus("browser-view", false);
        });
    let url = tab.map(|x| x.url.as_str()).unwrap_or("");
    let (glyph, tint, says) = if browser_file_path(url).is_some() {
        (&ic::DOC, t.text2, "A file on this computer")
    } else if url.starts_with("https://") {
        (&ic::LOCK, t.text2, "The connection to this site is encrypted")
    } else if url.starts_with("http://") {
        (&ic::INFO, t.warn, "Not secure: the connection to this site is not encrypted")
    } else {
        (&ic::GLOBE, t.text3, "No page yet")
    };
    let h = if mac { 26.0 } else { 34.0 };
    let mut b = row()
        .key("browser-url")
        .h(h)
        .w_full()
        .pl(if mac { 9.0 } else { 12.0 })
        .pr(if mac { 10.0 } else { 14.0 })
        .gap(if mac { 6.0 } else { 8.0 })
        .center_y()
        .radius(h / 2.0)
        .fill(t.field)
        .child(icon(glyph, if mac { 12.0 } else { 13.0 }).color(tint).key("browser-site").help(says))
        .child(input);
    if mac {
        b = b.border(0.5, t.field_border);
    }
    if edit.focused {
        b = b.box_shadow(rune::Shadow { spread: 2.0, color: t.focus, ..Default::default() });
    }
    b
}

/// "example.com says: …": the page's alert, confirm or prompt, with its answers.
fn dialog_bar(t: &Theme, tab: &BrowserTab, d: &BrowserDialog) -> El {
    let mac = t.mac();
    let who = page_host(&tab.url).or_else(|| browser_file_path(&tab.url).map(|_| "This page".to_string())).unwrap_or_else(|| "The page".into());
    let mut said = clip(d.message.trim(), 600);
    if let Some(answer) = d.default_text.as_deref().filter(|a| !a.is_empty()) {
        said.push_str(&format!(" (OK answers \u{201c}{}\u{201d})", clip(answer, 80)));
    }
    let mut bar = row()
        .key("browser-dialog")
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .px(12.0)
        .py(if mac { 8.0 } else { 10.0 })
        .center_y()
        .fill(Color::WHITE.alpha(0.06))
        .role("alertdialog")
        .label(format!("{who} says"))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(format!("{who} says")).font(TextStyle::new(t.fs, crate::look::MEDIUM)).color(t.text).truncate())
                .child(t.small(said).wrap_anywhere()),
        );
    if d.kind != "alert" {
        bar = bar.child(t.small_button("Cancel", |s| s.browser_action(BrowserAction::DismissDialog)).key("browser-dialog-cancel"));
    }
    bar = bar.child(t.small_button("OK", |s| s.browser_action(BrowserAction::AcceptDialog)).key("browser-dialog-ok"));
    bar.border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
}

/// Banner shown when a page calls WebAuthn in the embedded headless browser: native passkey
/// and security-key dialogs only appear in a real Chromium window.
fn passkey_bar(t: &Theme, tab: &BrowserTab) -> El {
    let mac = t.mac();
    let tab_id = tab.tab_id.clone();
    let count = tab.passkey_prompt;
    let mut bar = row()
        .key("browser-passkey")
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .px(12.0)
        .py(if mac { 8.0 } else { 10.0 })
        .center_y()
        .fill(t.warn_tint)
        .role("group")
        .label("Passkey sign-in needs a browser window")
        .child(icon(&ic::KEY, 15.0).color(t.warn))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text("Passkey sign-in needs a browser window").font(TextStyle::new(t.fs, crate::look::MEDIUM)).color(t.text).wrap_anywhere())
                .child(t.small("The built-in browser can't show passkey or security key prompts. Open this page in a browser window to sign in, then close it to come back here.").wrap_anywhere()),
        )
        .child(t.small_button("Dismiss", move |s| s.browser_dismiss_passkey(&tab_id, count)).key("browser-passkey-dismiss"))
        .child(t.small_button("Open in Window", |s| s.browser_open_window()).key("browser-passkey-open"));
    if mac {
        bar = bar.border_sides([0.0, 0.0, 0.5, 0.0], t.warn_border);
    }
    bar
}

/// The toolbar's button for the browser.
pub fn toggle_button(s: &App, t: &Theme) -> El {
    let shown = s.panel_shown() == Some(PanelTab::Browser);
    let label = format!("{} Browser ({})", if shown { "Hide" } else { "Show" }, keys(s.look, Cmd::ToggleBrowser));
    let b = t.icon_button(&ic::GLOBE, if t.mac() { 17.0 } else { 16.0 }, &label, |s, tx| crate::commands::run(s, Cmd::ToggleBrowser, tx)).key("toggle-browser").role("button").checked(shown);
    if shown { b.fill(Color::WHITE.alpha(if t.mac() { 0.10 } else { 0.12 })) } else { b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_png_becomes_bgra() {
        for (color, bytes, want) in [
            (png::ColorType::Rgb, vec![10u8, 20, 30, 40, 50, 60], vec![30u8, 20, 10, 255, 60, 50, 40, 255]),
            (png::ColorType::Rgba, vec![10, 20, 30, 255, 40, 50, 60, 255], vec![30, 20, 10, 255, 60, 50, 40, 255]),
        ] {
            let mut file = vec![];
            {
                let mut e = png::Encoder::new(&mut file, 2, 1);
                e.set_color(color);
                e.set_depth(png::BitDepth::Eight);
                e.write_header().unwrap().write_image_data(&bytes).unwrap();
            }
            assert_eq!(decode_picture(&file), Some((2, 1, want)), "{color:?}");
        }
        assert_eq!(decode_picture(b"\x89PNG not one"), None);
    }

    #[test]
    fn a_jpeg_becomes_bgra() {
        // 8x8 solid red, baseline JPEG.
        let jpeg = include_bytes!("../assets/test-red-8x8.jpg");
        let (w, h, px) = decode_jpeg(jpeg).expect("decodes");
        assert_eq!((w, h, px.len()), (8, 8, 8 * 8 * 4));
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        assert!(r > 200 && g < 60 && b < 60 && a == 255, "{b} {g} {r} {a}");
        assert!(decode_jpeg(b"not a jpeg").is_none());
    }

    #[test]
    fn frames_of_another_tab_are_not_shown() {
        let shown = Shown::default();
        shown.set_tab(Some("a".into()));
        assert!(!shown.show("b", 1, 2, 2, vec![0; 16], (2, 2)));
        assert!(shown.show("a", 1, 2, 2, vec![0; 16], (2, 2)));
        assert_eq!((shown.frames(), shown.page()), (1, Some((2, 2))));
        shown.set_tab(Some("b".into()));
        assert_eq!(shown.page(), None, "a new tab waits for its own picture");
    }
}
