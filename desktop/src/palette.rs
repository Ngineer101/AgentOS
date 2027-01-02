//! The command palette (⌘K / Ctrl+K): every action the app has, every session and every
//! settings page, found by typing a few letters and run with Return. It is the keyboard's way
//! to anything: an action with no key of its own is still two keystrokes and a word away, and
//! each row shows the key that would have done it directly.
//!
//! The commands come from [`crate::commands`] (`ALL`, `title`, `words`, `available`), which
//! the shortcuts list and the menus read too, so the three never disagree.

use crate::commands::{self, Cmd};
use crate::icons as ic;
use crate::look::{Theme, MEDIUM};
use crate::model::{App, Screen, Tab};
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};

pub struct Palette {
    pub open: bool,
    pub query: rune::TextEdit,
    /// The picked row, and the query it was picked under: typing starts again from the top.
    pub sel: usize,
    pub sel_query: String,
}

impl Default for Palette {
    fn default() -> Self {
        Palette { open: false, query: rune::TextEdit::new(""), sel: 0, sel_query: String::new() }
    }
}

/// What a row does.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Cmd(Cmd),
    Session(String),
    Settings(Tab),
    /// A new session in this workspace.
    NewIn(String),
    /// Open a file from the active session's folder.
    File(String),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub target: Target,
    pub title: String,
    /// Said after the title, fainter: a session's workspace, "Settings".
    pub detail: String,
    pub keys: String,
    pub glyph: &'static rune::Icon,
    /// Other words that find it.
    pub words: String,
}

/// How many sessions lead the list before anything is typed.
const RECENT: usize = 5;
/// The most rows shown; typing narrows the rest in.
const MOST: usize = 50;

/// How well `query` finds an item called `title` (also known by `words`): higher is better,
/// `None` is not at all. Every word of the query must be in the title or the other words; a
/// query that starts the title, or starts a word of it, beats one found inside a word, and
/// one found only in the other words comes last. Letters in order but apart ("nws" for "New
/// Session") count too, below any of those.
pub fn score(query: &str, title: &str, words: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let t = title.to_lowercase();
    let w = words.to_lowercase();
    let starts_word = |hay: &str, needle: &str| hay.split(|c: char| !c.is_alphanumeric()).any(|x| x.starts_with(needle));
    let mut total = 0;
    for part in q.split_whitespace() {
        total += if t.starts_with(part) {
            100
        } else if starts_word(&t, part) {
            80
        } else if t.contains(part) {
            50
        } else if starts_word(&w, part) {
            30
        } else if w.contains(part) {
            20
        } else {
            // Letters in order, each at the start of a word or straight after the last.
            let mut letters = part.chars();
            let mut want = letters.next();
            for c in t.chars() {
                if Some(c) == want {
                    want = letters.next();
                }
            }
            if want.is_some() || part.chars().count() < 2 {
                return None;
            }
            10
        };
    }
    // Between equals, the shorter title is the closer match.
    Some(total * 4 - (t.chars().count() as i32).min(60) / 15)
}

/// Everything the palette can do right now, in the order it shows with nothing typed.
pub fn items(s: &App) -> Vec<Item> {
    let mut out = vec![];
    let numbered = s.numbered();
    let open = match &s.screen {
        Screen::Session(id) => Some(id.as_str()),
        _ => None,
    };
    let session = |x: &agenthost_proto::Session| Item {
        target: Target::Session(x.session_id.clone()),
        title: s.session_title(x),
        detail: s.session_context(x),
        keys: numbered.iter().position(|n| *n == x.session_id).filter(|i| *i < 9).map(|i| commands::label(s.look, Cmd::Jump(i as u8 + 1))).unwrap_or_default(),
        glyph: &ic::BUBBLE,
        words: "session go open switch".into(),
    };
    let order = s.sidebar_order();
    let listed: Vec<&agenthost_proto::Session> = order.iter().filter(|id| Some(id.as_str()) != open).filter_map(|id| s.session(id)).collect();
    out.extend(listed.iter().take(RECENT).map(|x| session(x)));
    for cmd in commands::ALL {
        if commands::available(s, cmd) {
            out.push(Item { target: Target::Cmd(cmd), title: commands::title(s, cmd), detail: String::new(), keys: commands::label(s.look, cmd), glyph: commands::glyph(cmd), words: commands::words(cmd).into() });
        }
    }
    let settings = if s.look.mac() { "Settings" } else { "Preferences" };
    for tab in Tab::ALL {
        out.push(Item { target: Target::Settings(tab), title: format!("{settings}: {}", tab.title()), detail: String::new(), keys: String::new(), glyph: &ic::TAB_GENERAL, words: "settings preferences options".into() });
    }
    for w in &s.workspaces {
        out.push(Item { target: Target::NewIn(w.workspace_id.clone()), title: format!("New Session in {}", w.name), detail: crate::sheet::home_path(&w.path), keys: String::new(), glyph: &ic::PLUS, words: "start create workspace project".into() });
    }
    out.extend(listed.iter().skip(RECENT).map(|x| session(x)));
    out
}

/// The rows for what is typed, best first.
pub fn found(s: &App) -> Vec<Item> {
    let q = s.palette.query.text.trim();
    let all = items(s);
    if q.is_empty() {
        return all.into_iter().take(MOST).collect();
    }
    let mut hits: Vec<(i32, usize, Item)> = all.into_iter().enumerate().filter_map(|(i, it)| score(q, &it.title, &format!("{} {}", it.words, it.detail)).map(|sc| (sc, i, it))).collect();
    // Surface top fuzzy-matched files from the active session when typing a query.
    if s.files_available() && !s.browse.path_index.is_empty() {
        let base_idx = hits.len() + 10_000;
        for (fi, hit) in s.browse.fuzzy_hits(q, 10).into_iter().enumerate() {
            if let Some(entry) = s.browse.path_index.get(hit.path_idx) {
                let (dir, name) = match entry.path.rsplit_once('/') {
                    Some((d, n)) => (d.to_string(), n.to_string()),
                    None => (String::new(), entry.path.clone()),
                };
                let glyph = if crate::files::formats::is_raster_image_path(&entry.path) || entry.path.ends_with(".svg") {
                    &ic::IMAGE
                } else {
                    &ic::DOC
                };
                hits.push((
                    hit.score,
                    base_idx + fi,
                    Item {
                        target: Target::File(entry.path.clone()),
                        title: name,
                        detail: dir,
                        keys: String::new(),
                        glyph,
                        words: entry.path.clone(),
                    },
                ));
            }
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().take(MOST).map(|(_, _, it)| it).collect()
}

fn row_key(i: usize) -> String {
    format!("palette-row-{i}")
}

impl App {
    pub fn open_palette(&mut self) {
        self.menu = None;
        self.browse.quick_open.open = false;
        self.ensure_files_listed();
        self.palette = Palette { open: true, ..Default::default() };
        self.palette.query.focused = true;
    }

    pub fn close_palette(&mut self) {
        self.palette.open = false;
    }

    /// The picked row's place among `n` found.
    fn palette_sel(&self, n: usize) -> usize {
        if self.palette.sel_query == self.palette.query.text { self.palette.sel.min(n.saturating_sub(1)) } else { 0 }
    }

    fn palette_move(&mut self, by: i32, tx: &mut Tx) {
        let n = found(self).len();
        if n == 0 {
            return;
        }
        let at = (self.palette_sel(n) as i32 + by).rem_euclid(n as i32) as usize;
        self.palette.sel = at;
        self.palette.sel_query = self.palette.query.text.clone();
        tx.scroll_into_view_in("palette-list", row_key(at));
    }

    /// Do what the picked row says, and close.
    pub fn palette_run(&mut self, at: Option<usize>, tx: &mut Tx) {
        let list = found(self);
        let at = at.unwrap_or_else(|| self.palette_sel(list.len()));
        let Some(it) = list.into_iter().nth(at) else { return };
        self.close_palette();
        match it.target {
            Target::Cmd(c) => commands::run(self, c, tx),
            Target::Session(id) => {
                self.close_overlays();
                self.open_session(&id);
                tx.settle();
            }
            Target::Settings(tab) => self.open_settings(tab),
            Target::NewIn(ws) => {
                self.close_overlays();
                self.open_new_session_in(&ws);
            }
            Target::File(path) => {
                self.close_overlays();
                self.open_file(&path);
            }
        }
    }
}

/// A key while the palette is open. It keeps every key from the window under it.
pub fn key(s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    let plain = ev.mods == rune::Mods::default();
    let ctrl = ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
    match &ev.key {
        _ if commands::matches(s.look, Cmd::Palette, ev, tx) => s.close_palette(),
        Key::Escape => s.close_palette(),
        Key::Down if plain => s.palette_move(1, tx),
        Key::Up if plain => s.palette_move(-1, tx),
        // As in a shell and in other palettes.
        _ if ctrl && ev.is_command('n') => s.palette_move(1, tx),
        _ if ctrl && ev.is_command('p') => s.palette_move(-1, tx),
        Key::Enter => s.palette_run(None, tx),
        // The field's own keys (typing, the caret, select all, paste).
        _ => return false,
    }
    true
}

/// A chord as key caps: "Ctrl+Shift+N" is three, "⌥⌘A" one.
pub fn keycaps(t: &Theme, spec: &str) -> El {
    let mut r = row().gap(3.0).center_y();
    for p in spec.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        r = r.child(row().h(18.0).min_w(18.0).px(5.0).center().radius(4.0).fill(Color::WHITE.alpha(0.10)).child(text(p.to_string()).font(TextStyle::new(11.0, MEDIUM)).color(t.text2)));
    }
    r
}

/// The palette over the window, when it is open.
pub fn layer(s: &App, t: &Theme) -> Option<El> {
    if !s.palette.open {
        return None;
    }
    let mac = t.mac();
    let list = found(s);
    let sel = s.palette_sel(list.len());
    let row_h = if mac { 36.0 } else { 40.0 };
    let input = rune::text_input(&s.palette.query, TextStyle::new(if mac { 15.0 } else { 16.0 }, 400.0))
        .single_line()
        .key("palette-input")
        .label("Command palette")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Type a command or a session's name", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.palette.query)
        .on_input_key(key);
    let head = row().w_full().h(if mac { 48.0 } else { 52.0 }).px(16.0).gap(10.0).center_y().child(icon(&ic::SEARCH, 15.0).color(t.text2)).child(input);
    let mut rows = col().key("palette-list").w_full().max_h(300.0).padding(6.0).scroll(ScrollSpec { stick_bottom: false }).role("listbox").label("Results");
    for (i, it) in list.iter().enumerate() {
        let picked = i == sel;
        let mut r = row()
            .key(row_key(i))
            .w_full()
            .h(row_h)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(t.row_radius)
            .role("option")
            .label(it.title.clone())
            .on_press(move |s: &mut App, tx: &mut Tx| s.palette_run(Some(i), tx))
            .child(icon(it.glyph, 15.0).color(if picked { t.text } else { t.text2 }))
            .child(text(it.title.clone()).font(t.font()).color(t.text).truncate().shrink().min_w(0.0));
        if !it.detail.is_empty() {
            r = r.child(text(it.detail.clone()).font(t.font_small()).color(t.text3).truncate().shrink().min_w(0.0));
        }
        r = r.child(el().grow(1.0));
        if !it.keys.is_empty() {
            r = r.child(keycaps(t, &it.keys));
        }
        rows = rows.child(if picked { r.fill(Color::WHITE.alpha(0.10)) } else { r.hover(Color::WHITE.alpha(0.05)) });
    }
    if list.is_empty() {
        rows = rows.child(row().key("palette-none").w_full().h(72.0).center().child(t.small(format!("Nothing matches “{}”", s.palette.query.text.trim()))));
    }
    let hint = |keys: &str, what: &str| row().gap(6.0).center_y().child(keycaps(t, keys)).child(text(what.to_string()).font(t.font_small()).color(t.text3));
    let foot = row()
        .w_full()
        .h(32.0)
        .px(14.0)
        .gap(16.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], Color::WHITE.alpha(0.08))
        .child(hint("↑↓", "Choose"))
        .child(hint(if mac { "↩" } else { "Enter" }, "Run"))
        .child(hint(if mac { "esc" } else { "Esc" }, "Close"))
        .child(el().grow(1.0))
        .child(t.faint(format!("{} of {}", list.len().min(MOST), items(s).len())));
    let panel = t
        .floating(col().key("palette").w(640.0).max_w(640.0).shrink(), 4)
        .radius(t.dialog_radius)
        .modal(true, |s: &mut App| s.close_palette())
        .child(head)
        .child(el().w_full().h(1.0).fill(Color::WHITE.alpha(0.08)))
        .child(rows)
        .child(foot);
    Some(crate::sheet::scrim("palette-layer", 0.28, |s| s.close_palette()).px(30.0).pt(96.0).items_center().child(panel))
}
