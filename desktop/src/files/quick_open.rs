//! Quick Open (`⌘P` / `Ctrl+P`): fuzzy file picker for the open session with recent files
//! first, git-modified files boosted, and `:line` / `file:line` jump syntax.

use crate::commands::{self, Cmd};
use crate::files::search::{parse_quick_open_query, FuzzyHit};
use crate::files::Load;
use crate::icons as ic;
use crate::look::{Theme, MEDIUM};
use crate::model::App;
use crate::palette::keycaps;
use rune::{col, el, icon, row, text, Color, El, Key, KeyEvent, Mods, ScrollSpec, TextEdit, TextHighlight, TextStyle, Tx};
use std::ops::Range;

/// Maximum rows rendered in the Quick Open list.
const QUICK_OPEN_MAX: usize = 50;

pub struct QuickOpenState {
    pub open: bool,
    pub query: TextEdit,
    pub sel: usize,
    pub sel_query: String,
}

impl Default for QuickOpenState {
    fn default() -> Self {
        QuickOpenState {
            open: false,
            query: TextEdit::new(""),
            sel: 0,
            sel_query: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
struct QuickOpenRow {
    path: String,
    line: Option<usize>,
    ranges: Vec<Range<usize>>,
    recent: bool,
    modified: bool,
    jump_current: bool,
}

fn quick_open_rows(s: &App) -> Vec<QuickOpenRow> {
    let f = &s.browse;
    let (file_q, line) = parse_quick_open_query(&f.quick_open.query.text);

    // Pure `:line` syntax jumps inside the currently open file.
    if file_q.is_empty() && line.is_some() {
        if let Some(open) = f.open() {
            return vec![QuickOpenRow {
                path: open.path.clone(),
                line,
                ranges: Vec::new(),
                recent: false,
                modified: false,
                jump_current: true,
            }];
        }
        return Vec::new();
    }

    if file_q.is_empty() {
        // Recent files first, then changed files, then remaining session files.
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for p in &f.recent_files {
            if seen.insert(p.as_str()) {
                out.push(QuickOpenRow {
                    path: p.clone(),
                    line: None,
                    ranges: Vec::new(),
                    recent: true,
                    modified: f.counts.contains_key(p),
                    jump_current: false,
                });
                if out.len() >= QUICK_OPEN_MAX {
                    return out;
                }
            }
        }
        for p in f.counts.keys() {
            if seen.insert(p.as_str()) {
                out.push(QuickOpenRow {
                    path: p.clone(),
                    line: None,
                    ranges: Vec::new(),
                    recent: false,
                    modified: true,
                    jump_current: false,
                });
                if out.len() >= QUICK_OPEN_MAX {
                    return out;
                }
            }
        }
        for p in &f.paths {
            if seen.insert(p.as_str()) {
                out.push(QuickOpenRow {
                    path: p.clone(),
                    line: None,
                    ranges: Vec::new(),
                    recent: false,
                    modified: false,
                    jump_current: false,
                });
                if out.len() >= QUICK_OPEN_MAX {
                    break;
                }
            }
        }
        return out;
    }

    let hits: Vec<FuzzyHit> = f.fuzzy_hits(file_q, QUICK_OPEN_MAX);
    hits.into_iter()
        .filter_map(|h| {
            let entry = f.path_index.get(h.path_idx)?;
            let recent = f.recent_files.iter().any(|r| r == &entry.path);
            let modified = f.counts.contains_key(&entry.path);
            Some(QuickOpenRow {
                path: entry.path.clone(),
                line,
                ranges: h.ranges,
                recent,
                modified,
                jump_current: false,
            })
        })
        .collect()
}

fn qo_row_key(i: usize) -> String {
    format!("quick-open-row-{i}")
}

impl App {
    pub fn open_quick_open(&mut self, tx: &mut Tx) {
        if !self.files_available() {
            return;
        }
        self.close_overlays();
        self.ensure_files_listed();
        self.browse.quick_open = QuickOpenState {
            open: true,
            ..Default::default()
        };
        self.browse.quick_open.query.focused = true;
        self.browse.focus_wanted = Some("quick-open-input");
        tx.focus_when_shown("quick-open-input", false);
    }

    pub fn close_quick_open(&mut self) {
        self.browse.quick_open.open = false;
    }

    fn quick_open_sel(&self, n: usize) -> usize {
        let qo = &self.browse.quick_open;
        if qo.sel_query == qo.query.text {
            qo.sel.min(n.saturating_sub(1))
        } else {
            0
        }
    }

    fn quick_open_move(&mut self, by: i32, tx: &mut Tx) {
        let n = quick_open_rows(self).len();
        if n == 0 {
            return;
        }
        let at = (self.quick_open_sel(n) as i32 + by).rem_euclid(n as i32) as usize;
        self.browse.quick_open.sel = at;
        self.browse.quick_open.sel_query = self.browse.quick_open.query.text.clone();
        tx.scroll_into_view_in("quick-open-list", qo_row_key(at));
    }

    pub fn quick_open_run(&mut self, at: Option<usize>) {
        let rows = quick_open_rows(self);
        let idx = at.unwrap_or_else(|| self.quick_open_sel(rows.len()));
        let Some(row) = rows.into_iter().nth(idx) else {
            self.close_quick_open();
            return;
        };
        self.close_quick_open();
        if row.jump_current {
            if let Some(l) = row.line {
                self.jump_to_line(l);
            }
        } else {
            self.open_file_at(&row.path, row.line);
        }
    }
}

/// Key handler while the Quick Open modal is visible.
pub fn quick_open_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let plain = ev.mods == Mods::default();
    let ctrl = ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
    match &ev.key {
        _ if commands::matches(s.look, Cmd::QuickOpen, ev, tx) => s.close_quick_open(),
        Key::Escape => s.close_quick_open(),
        Key::Down if plain => s.quick_open_move(1, tx),
        Key::Up if plain => s.quick_open_move(-1, tx),
        _ if ctrl && ev.is_command('n') => s.quick_open_move(1, tx),
        _ if ctrl && ev.is_command('p') => s.quick_open_move(-1, tx),
        Key::Enter => s.quick_open_run(None),
        _ => return false,
    }
    true
}

/// Floating Quick Open overlay mounted in `view::view`.
pub fn quick_open_layer(s: &App, t: &Theme) -> Option<El> {
    if !s.browse.quick_open.open {
        return None;
    }
    let mac = t.mac();
    let list = quick_open_rows(s);
    let sel = s.quick_open_sel(list.len());
    let row_h = if mac { 36.0 } else { 40.0 };

    let input = rune::text_input(&s.browse.quick_open.query, TextStyle::new(if mac { 15.0 } else { 16.0 }, 400.0))
        .single_line()
        .key("quick-open-input")
        .label("Quick open file")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Open file by name, or :line to jump…", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.browse.quick_open.query)
        .on_input_key(quick_open_key);

    let head = row()
        .w_full()
        .h(if mac { 48.0 } else { 52.0 })
        .px(16.0)
        .gap(10.0)
        .center_y()
        .child(icon(&ic::SEARCH, 15.0).color(t.text2))
        .child(input);

    let mut rows = col()
        .key("quick-open-list")
        .w_full()
        .max_h(320.0)
        .padding(6.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .role("listbox")
        .label("Files");

    let hl_color = t.accent.alpha(0.30);
    for (i, it) in list.iter().enumerate() {
        let picked = i == sel;
        let (dir, name) = match it.path.rsplit_once('/') {
            Some((d, n)) => (d, n),
            None => ("", it.path.as_str()),
        };
        let name_off = if dir.is_empty() { 0 } else { dir.len() + 1 };
        let name_hls: Vec<TextHighlight> = it
            .ranges
            .iter()
            .filter_map(|r| {
                let s = r.start.max(name_off).saturating_sub(name_off);
                let e = r.end.min(it.path.len()).saturating_sub(name_off);
                (s < e && e <= name.len()).then(|| TextHighlight::new(s..e, hl_color))
            })
            .collect();
        let dir_hls: Vec<TextHighlight> = if dir.is_empty() {
            Vec::new()
        } else {
            it.ranges
                .iter()
                .filter_map(|r| {
                    let s = r.start.min(dir.len());
                    let e = r.end.min(dir.len());
                    (s < e).then(|| TextHighlight::new(s..e, hl_color))
                })
                .collect()
        };

        let title_label = if it.jump_current {
            format!("Go to line {} in {}", it.line.unwrap_or(1), name)
        } else if let Some(l) = it.line {
            format!("{name}:{l}")
        } else {
            name.to_string()
        };

        let glyph = if it.jump_current {
            &ic::JUMP
        } else if crate::files::formats::is_raster_image_path(&it.path) || it.path.ends_with(".svg") {
            &ic::IMAGE
        } else {
            &ic::DOC
        };

        let mut r = row()
            .key(qo_row_key(i))
            .w_full()
            .h(row_h)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(t.row_radius)
            .role("option")
            .label(it.path.clone())
            .on_press(move |s: &mut App, _: &mut Tx| s.quick_open_run(Some(i)))
            .child(icon(glyph, 14.0).color(if picked { t.text } else { t.text2 }))
            .child(
                text(title_label)
                    .font(TextStyle::new(t.fs, MEDIUM))
                    .color(t.text)
                    .text_highlights(name_hls)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
        if !dir.is_empty() && !it.jump_current {
            r = r.child(
                text(dir.to_string())
                    .font(t.font_small())
                    .color(t.text3)
                    .text_highlights(dir_hls)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
        }
        r = r.child(el().grow(1.0));
        if it.recent {
            r = r.child(
                row()
                    .h(18.0)
                    .px(6.0)
                    .center()
                    .radius(4.0)
                    .fill(Color::WHITE.alpha(0.07))
                    .child(text("Recent").font(TextStyle::new(10.5, MEDIUM)).color(t.text2)),
            );
        } else if it.modified {
            r = r.child(
                row()
                    .h(18.0)
                    .px(6.0)
                    .center()
                    .radius(4.0)
                    .fill(t.warn.alpha(0.16))
                    .child(text("Changed").font(TextStyle::new(10.5, MEDIUM)).color(t.warn)),
            );
        }
        rows = rows.child(if picked {
            r.fill(Color::WHITE.alpha(0.10))
        } else {
            r.hover(Color::WHITE.alpha(0.05))
        });
    }

    if list.is_empty() {
        let msg = if s.browse.listing == Load::Loading {
            "Loading files…".to_string()
        } else if s.browse.quick_open.query.text.trim().is_empty() {
            "No files listed for this session.".to_string()
        } else {
            format!("No files match “{}”", s.browse.quick_open.query.text.trim())
        };
        rows = rows.child(row().key("quick-open-none").w_full().h(72.0).center().child(t.small(msg)));
    }

    let hint = |keys: &str, what: &str| {
        row()
            .gap(6.0)
            .center_y()
            .child(keycaps(t, keys))
            .child(text(what.to_string()).font(t.font_small()).color(t.text3))
    };
    let foot = row()
        .w_full()
        .h(32.0)
        .px(14.0)
        .gap(16.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], Color::WHITE.alpha(0.08))
        .child(hint("↑↓", "Choose"))
        .child(hint(if mac { "↩" } else { "Enter" }, "Open"))
        .child(hint(":42", "Jump to line"))
        .child(el().grow(1.0))
        .child(t.faint(format!("{} files", s.browse.paths.len())));

    let panel = t
        .floating(col().key("quick-open").w(640.0).max_w(640.0).shrink(), 4)
        .radius(t.dialog_radius)
        .modal(true, |s: &mut App| s.close_quick_open())
        .child(head)
        .child(el().w_full().h(1.0).fill(Color::WHITE.alpha(0.08)))
        .child(rows)
        .child(foot);

    Some(
        crate::sheet::scrim("quick-open-layer", 0.28, |s| s.close_quick_open())
            .px(30.0)
            .pt(96.0)
            .items_center()
            .child(panel),
    )
}
