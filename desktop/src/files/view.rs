//! Views for the Changes and Files panel tabs:
//! diff viewer, multi-tab open file strip, file bar with history & format modes,
//! inline Find & Go-to-Line bars, image zoom pane + fullscreen lightbox, Markdown/Mermaid
//! previews, virtualized CSV/TSV table, Pretty JSON, code view with search/jump highlights,
//! binary info/hex + external opener, fuzzy file filter, and workspace code search.

use crate::commands::{label as keys, run, Cmd};
use crate::files::formats::{FileFormat, ViewMode};
use crate::files::{code_scroll_key, size_label, Change, FilesMode, Load, OpenFile};
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM, PRESS_SCALE};
use crate::model::{App, Conn, PanelTab};
use crate::view::clip;
use agenthost_proto::ReviewPinStatus;
use rune::{
    col, el, icon, rich, row, text, Align, Color, El, GrowthSpec, Key, KeyEvent, Mods, ScrollSpec,
    TextHighlight, TextStyle, Tx,
};
use rune_kit::diff::{DiffMode, DiffView, FileStatus};
use rune_kit::syntax::SyntaxTheme;
use rune_kit::{FileNode, Kit, Markdown, MarkdownStyle, Preview, TextInput, Tree, TreeItem};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// The toolbar's button for the open session's changes.
pub fn toggle_button(s: &App, t: &Theme) -> El {
    let shown = s.panel_shown() == Some(PanelTab::Changes);
    let label = format!("{} Changes ({})", if shown { "Hide" } else { "Show" }, keys(s.look, Cmd::ToggleChanges));
    let b = t
        .icon_button(&ic::DIFF, if t.mac() { 17.0 } else { 16.0 }, &label, |s, tx| {
            run(s, Cmd::ToggleChanges, tx)
        })
        .key("toggle-changes")
        .role("button")
        .checked(shown);
    if shown {
        b.fill(Color::WHITE.alpha(if t.mac() { 0.10 } else { 0.12 }))
    } else {
        b
    }
}

fn note(t: &Theme, key: &str, msg: impl Into<String>) -> El {
    col()
        .key(key.to_string())
        .w_full()
        .grow(1.0)
        .center()
        .px(24.0)
        .child(text(msg.into()).font(t.font_small()).color(t.text2).wrap_anywhere().align(Align::Center))
}

/// The strip under the panel's header.
fn strip(t: &Theme) -> El {
    let r = row()
        .w_full()
        .h(if t.mac() { 38.0 } else { 44.0 })
        .px(if t.mac() { 10.0 } else { 10.0 })
        .gap(6.0)
        .center_y();
    if t.mac() {
        r.border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
    } else {
        r.border_sides([0.0, 0.0, 1.0, 0.0], t.sep)
    }
}

fn refresh_button(t: &Theme) -> El {
    t.icon_button(&ic::REFRESH, if t.mac() { 13.0 } else { 15.0 }, "Refresh", |s: &mut App, _: &mut Tx| {
        s.files_refresh()
    })
    .key("files-refresh")
}

fn segment(
    t: &Theme,
    glyph: &'static rune::Icon,
    label: &'static str,
    key: &'static str,
    on: bool,
    mode: DiffMode,
) -> El {
    let r = row()
        .key(key)
        .h(if t.mac() { 22.0 } else { 28.0 })
        .px(8.0)
        .center()
        .radius(t.btn_radius - 1.0)
        .role("radio")
        .label(label)
        .help(label)
        .checked(on)
        .focusable(true)
        .on_press(move |s: &mut App| s.browse.diff.set_mode(mode))
        .child(icon(glyph, if t.mac() { 13.0 } else { 15.0 }).color(if on { t.text } else { t.text2 }));
    if on {
        r.fill(Color::WHITE.alpha(0.12))
    } else {
        r.hover(Color::WHITE.alpha(0.05))
    }
}

fn text_pill(
    t: &Theme,
    label: &str,
    key: &str,
    on: bool,
    on_press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let r = row()
        .key(key.to_string())
        .h(if t.mac() { 22.0 } else { 26.0 })
        .px(8.0)
        .center()
        .radius(t.btn_radius - 1.0)
        .role("radio")
        .label(label.to_string())
        .checked(on)
        .focusable(true)
        .press_scale(PRESS_SCALE)
        .on_press(on_press)
        .child(
            text(label.to_string())
                .font(TextStyle::new(t.fs_small, if on { MEDIUM } else { 400.0 }))
                .color(if on { t.text } else { t.text2 }),
        );
    if on {
        r.fill(Color::WHITE.alpha(0.13))
    } else {
        r.hover(Color::WHITE.alpha(0.06))
    }
}

fn toggle_chip(
    t: &Theme,
    label: &str,
    help: &str,
    key: &str,
    on: bool,
    on_press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let r = row()
        .key(key.to_string())
        .h(if t.mac() { 22.0 } else { 26.0 })
        .px(6.0)
        .center()
        .radius(t.btn_radius - 1.0)
        .role("checkbox")
        .label(help.to_string())
        .help(help.to_string())
        .checked(on)
        .focusable(true)
        .press_scale(PRESS_SCALE)
        .on_press(on_press)
        .child(
            text(label.to_string())
                .font(TextStyle::new(t.fs_mono_small, MEDIUM).mono())
                .color(if on { t.accent_text } else { t.text2 }),
        );
    if on {
        r.fill(t.accent.alpha(0.18)).border(0.5, t.accent.alpha(0.45))
    } else {
        r.fill(Color::WHITE.alpha(0.05)).hover(Color::WHITE.alpha(0.09))
    }
}

// ---- Changes tab -------------------------------------------------------------------------

/// The Changes tab.
pub fn changes(s: &App, t: &Theme, k: &Kit) -> El {
    let body = col().key("changes-body").w_full().grow(1.0).min_h(0.0);
    if s.conn != Conn::Connected {
        return body.child(note(t, "changes-note", "Not connected to the host."));
    }
    let f = &s.browse;
    let files = f.diff.files();
    let summary = match &f.changes {
        Load::Ready => {
            let (a, d) = files.iter().fold((0, 0), |(a, d), x| (a + x.additions(), d + x.deletions()));
            let n = match files.len() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            };
            row()
                .key("changes-summary")
                .gap(8.0)
                .center_y()
                .min_w(0.0)
                .shrink()
                .child(text(n).font(t.font_small()).color(t.text))
                .child(text(format!("+{a}")).font(t.font_mono()).color(t.ok))
                .child(text(format!("\u{2212}{d}")).font(t.font_mono()).color(t.danger))
                .child(
                    text(match &f.against {
                        Some(a) => format!("against {a}"),
                        None => format!("on {}", f.branch),
                    })
                    .key("changes-against")
                    .font(t.font_small())
                    .color(t.text2)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
                )
        }
        _ => row().key("changes-summary").child(text("Changes").font(t.font_small()).color(t.text2)),
    };
    let split = f.diff.mode() == DiffMode::Split;
    let modes = row()
        .key("changes-mode")
        .gap(2.0)
        .padding(2.0)
        .radius(t.btn_radius)
        .fill(Color::WHITE.alpha(0.06))
        .role("radiogroup")
        .label("Layout")
        .child(segment(t, &ic::UNIFIED, "Unified: one column", "changes-unified", !split, DiffMode::Unified))
        .child(segment(t, &ic::SPLIT, "Split: before and after, side by side", "changes-split", split, DiffMode::Split));
    let bar = strip(t)
        .key("changes-bar")
        .child(summary)
        .child(el().grow(1.0))
        .child(modes)
        .child(refresh_button(t));

    let content = match &f.changes {
        Load::Idle | Load::Loading => note(t, "changes-note", "Loading changes…"),
        Load::Failed(e) => note(t, "changes-note", format!("Could not load the changes: {e}")),
        Load::Ready if files.is_empty() => note(
            t,
            "changes-note",
            match &f.against {
                Some(a) => format!("No changes yet on {} against {a}.", f.branch),
                None => format!("No changes yet on {}.", f.branch),
            },
        ),
        Load::Ready => {
            let t2 = t.clone();
            DiffView::new(|s: &App| &s.browse.diff, |s: &mut App| &mut s.browse.diff)
                .key("changes-diff")
                .header_actions(move |s: &App, i| {
                    let Some(file) = s.browse.diff.files().get(i) else { return el() };
                    if file.status == FileStatus::Deleted {
                        return el();
                    }
                    let path = file.path().to_string();
                    let can_comment = s.host_has_review();
                    let mut actions = row().gap(2.0);
                    if can_comment {
                        let cpath = path.clone();
                        actions = actions.child(
                            t2.icon_button(&ic::BUBBLE, 12.0, "Add Review Comment", move |s: &mut App, _: &mut Tx| {
                                s.begin_review_comment(&cpath, 0, None);
                            })
                            .key(format!("changes-comment-{i}")),
                        );
                    }
                    actions.child(
                        t2.icon_button(&ic::DOC, 12.0, "Open File", move |s: &mut App, _: &mut Tx| {
                            s.open_file(&path)
                        })
                        .key(format!("changes-open-{i}")),
                    )
                })
                .build(s, k)
        }
    };
    let mut body = body.child(bar);
    if f.changes_truncated {
        body = body.child(
            row()
                .key("changes-truncated")
                .w_full()
                .px(12.0)
                .py(6.0)
                .child(text("This is a long diff: some files are left out.").font(t.font_small()).color(t.warn)),
        );
    }
    body = body.child(content);
    if let Some(tray) = review_tray(s, t) {
        body = body.child(tray);
    }
    body
}

// ---- Files tab (multi-tab bar, tree / fuzzy filter, workspace search, file viewers) ------

fn tree_label(n: &FileNode<Change>) -> &str {
    &n.name
}

/// The Files tab: multi-tab strip (when files are open), then either the active open file
/// or the Browse/Search explorer view.
pub fn files(s: &App, t: &Theme, k: &Kit) -> El {
    let mut body = col().key("files-body").w_full().grow(1.0).min_h(0.0);
    if s.conn != Conn::Connected {
        return body.child(note(t, "files-note", "Not connected to the host."));
    }
    let f = &s.browse;
    if !f.tabs.is_empty() {
        body = body.child(tab_strip(s, t));
    }

    if let Some(open) = f.open() {
        body = body.child(file_bar(s, t, open));
        if open.find.open {
            body = body.child(find_bar(t, k, open));
        }
        if open.goto_open {
            body = body.child(goto_bar(t, open));
        }
        body = body.child(file_view(s, t, k, open));
        if let Some(tray) = review_tray(s, t) {
            body = body.child(tray);
        }
        return body;
    }

    // Explorer / Workspace Code Search view.
    let browse_on = f.mode == FilesMode::Browse;
    let mode_switch = row()
        .key("files-mode-switch")
        .gap(2.0)
        .padding(2.0)
        .radius(t.btn_radius)
        .fill(Color::WHITE.alpha(0.06))
        .role("radiogroup")
        .label("Files view mode")
        .child(text_pill(t, "Files", "files-mode-browse", browse_on, |s, _| {
            s.browse.mode = FilesMode::Browse;
        }))
        .child(text_pill(t, "Search", "files-mode-search", !browse_on, |s, tx| {
            s.open_file_search(tx);
        }));

    let quick_btn = t
        .icon_button_cmd(&ic::JUMP, if t.mac() { 13.0 } else { 15.0 }, "Quick Open File", Cmd::QuickOpen, |s, tx| {
            s.open_quick_open(tx)
        })
        .key("files-quick-open");

    let bar = strip(t)
        .key("files-bar")
        .px(8.0)
        .child(mode_switch)
        .child(el().grow(1.0))
        .child(quick_btn)
        .child(refresh_button(t));

    body = body.child(bar);
    body = match f.mode {
        FilesMode::Browse => body.child(browse_view(s, t, k)),
        FilesMode::Search => body.child(workspace_search_view(s, t, k)),
    };
    if let Some(tray) = review_tray(s, t) {
        body = body.child(tray);
    }
    body
}

/// Horizontal scrollable strip of open file tabs + explorer button + Quick Open `+`.
fn tab_strip(s: &App, t: &Theme) -> El {
    let f = &s.browse;
    // Detect duplicate basenames so two `mod.rs` tabs disambiguate with parent folder.
    let mut name_counts: HashMap<&str, usize> = HashMap::new();
    for tab in &f.tabs {
        let base = tab.path.rsplit('/').next().unwrap_or(&tab.path);
        *name_counts.entry(base).or_default() += 1;
    }

    let h = if t.mac() { 30.0 } else { 34.0 };
    let explorer_active = f.active_tab.is_none();
    let explorer_btn = row()
        .key("file-tabs-explorer")
        .h(h - 6.0)
        .px(7.0)
        .gap(4.0)
        .center_y()
        .radius(t.btn_radius - 1.0)
        .role("tab")
        .label("File Explorer")
        .help("Back to File Explorer")
        .checked(explorer_active)
        .focusable(true)
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.close_file();
            tx.focus("files-tree", false);
        })
        .child(icon(&ic::FOLDER, 12.0).color(if explorer_active { t.text } else { t.text2 }));
    let explorer_btn = if explorer_active {
        explorer_btn.fill(Color::WHITE.alpha(0.12))
    } else {
        explorer_btn.hover(Color::WHITE.alpha(0.06))
    };

    let mut tabs_row = row().gap(3.0).center_y();
    for (i, tab) in f.tabs.iter().enumerate() {
        let active = f.active_tab == Some(i);
        let base = tab.path.rsplit('/').next().unwrap_or(&tab.path);
        let label = if name_counts.get(base).copied().unwrap_or(0) > 1 {
            // Show `parent/file` to disambiguate.
            let mut parts = tab.path.rsplit('/');
            let file = parts.next().unwrap_or(base);
            match parts.next() {
                Some(parent) => format!("{parent}/{file}"),
                None => file.to_string(),
            }
        } else {
            base.to_string()
        };

        let glyph = match tab.format {
            FileFormat::Image { .. } => &ic::IMAGE,
            FileFormat::Csv { .. } => &ic::TABLE,
            FileFormat::Code | FileFormat::Json => &ic::CODE,
            _ => &ic::DOC,
        };
        let modified = f.counts.contains_key(&tab.path);

        let close_btn = row()
            .key(format!("file-tab-close-{i}"))
            .size(16.0, 16.0)
            .center()
            .radius(3.0)
            .role("button")
            .label(format!("Close {label}"))
            .help("Close tab")
            .hover(Color::WHITE.alpha(0.14))
            .on_press(move |s: &mut App| s.close_file_tab(i))
            .child(icon(&ic::CLOSE, 8.0).color(if active { t.text2 } else { t.text3 }));

        let mut pill = row()
            .key(format!("file-tab-{i}"))
            .h(h - 6.0)
            .pl(7.0)
            .pr(4.0)
            .gap(5.0)
            .center_y()
            .radius(t.btn_radius - 1.0)
            .role("tab")
            .label(tab.path.clone())
            .help(tab.path.clone())
            .checked(active)
            .focusable(true)
            .on_press(move |s: &mut App| s.select_file_tab(i))
            .child(icon(glyph, 11.5).color(if active { t.accent_text } else { t.text3 }))
            .child(
                text(clip(&label, 28))
                    .font(TextStyle::new(t.fs_small, if active { MEDIUM } else { 400.0 }))
                    .color(if active {
                        t.text
                    } else if modified {
                        t.warn
                    } else {
                        t.text2
                    }),
            )
            .child(close_btn);
        pill = if active {
            pill.fill(Color::WHITE.alpha(0.12)).border(0.5, Color::WHITE.alpha(0.10))
        } else {
            pill.hover(Color::WHITE.alpha(0.06))
        };
        tabs_row = tabs_row.child(pill);
    }

    let tabs_scroll = row()
        .key("file-tabs-scroll")
        .grow(1.0)
        .min_w(0.0)
        .h(h)
        .center_y()
        .scroll_x()
        .child(tabs_row);

    let add_btn = t
        .icon_action(&ic::PLUS_SMALL, "Quick Open File", |s: &mut App, tx: &mut Tx| {
            s.open_quick_open(tx)
        })
        .key("file-tabs-add");

    row()
        .key("file-tabs")
        .w_full()
        .h(h)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .fill(Color::BLACK.alpha(0.12))
        .border_sides([0.0, 0.0, if t.mac() { 0.5 } else { 1.0 }, 0.0], t.sep)
        .child(explorer_btn)
        .child(tabs_scroll)
        .child(add_btn)
}

/// Explorer body: fuzzy filter bar, optional recent chips, and either fuzzy results or FileTree.
fn browse_view(s: &App, t: &Theme, k: &Kit) -> El {
    let f = &s.browse;
    let mut wrap = col().key("files-browse").w_full().grow(1.0).min_h(0.0);

    let filter = TextInput::new(&f.filter)
        .placeholder("Filter files (fuzzy)…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut App| &mut s.browse.filter)
        .on_change(|s: &mut App, _| s.apply_file_filter())
        .on_key(|s: &mut App, ev: &KeyEvent, _| {
            if s.browse.filter_hits.is_empty() {
                return false;
            }
            let n = s.browse.filter_hits.len();
            match ev.key {
                Key::Down => {
                    s.browse.filter_sel = (s.browse.filter_sel + 1) % n;
                    true
                }
                Key::Up => {
                    s.browse.filter_sel = (s.browse.filter_sel + n - 1) % n;
                    true
                }
                Key::Enter => {
                    if let Some(hit) = s.browse.filter_hits.get(s.browse.filter_sel) {
                        if let Some(entry) = s.browse.path_index.get(hit.path_idx) {
                            let p = entry.path.clone();
                            s.open_file(&p);
                        }
                    }
                    true
                }
                _ => false,
            }
        })
        .build(k)
        .key("files-filter")
        .grow(1.0)
        .min_w(0.0);

    wrap = wrap.child(row().w_full().px(8.0).pt(8.0).pb(4.0).child(filter));

    let content = match &f.listing {
        Load::Idle | Load::Loading => note(t, "files-note", "Loading files…"),
        Load::Failed(e) => note(t, "files-note", format!("Could not list the files: {e}")),
        Load::Ready if f.paths.is_empty() => note(t, "files-note", "This folder is empty."),
        Load::Ready if !f.filter.text.trim().is_empty() => fuzzy_results_view(s, t),
        Load::Ready => {
            let mut body = col().w_full().grow(1.0).min_h(0.0);
            if !f.recent_files.is_empty() {
                body = body.child(recent_strip(s, t));
            }
            let faint = t.text2;
            let tree = Tree::new(|s: &App| &s.browse.tree, |s: &mut App| &mut s.browse.tree, tree_label)
                .name("Files")
                .row(move |n, r| {
                    let item = TreeItem::file(n, r);
                    match n.data {
                        Some(c) if c.added + c.removed > 0 => item.changes(c.added, c.removed),
                        Some(c) if c.new => item.badge("New"),
                        _ if n.dir => item.label_color(faint),
                        _ => item,
                    }
                })
                .on_open(|s: &mut App, id, _| {
                    let id = id.to_string();
                    s.open_file(&id);
                })
                .build(s, k)
                .grow(1.0)
                .min_h(0.0);
            body.child(col().key("files-tree-wrap").w_full().grow(1.0).min_h(0.0).px(6.0).pt(4.0).child(tree))
        }
    };

    wrap = wrap.child(content);
    if f.listing_truncated {
        wrap = wrap.child(
            row()
                .key("files-truncated")
                .w_full()
                .px(12.0)
                .py(6.0)
                .child(text("Only the first 50,000 files are listed.").font(t.font_small()).color(t.warn)),
        );
    }
    wrap
}

/// Compact MRU recent-files strip shown above the tree once the user has opened files.
fn recent_strip(s: &App, t: &Theme) -> El {
    let mut chips = row().gap(4.0).center_y();
    for (i, path) in s.browse.recent_files.iter().take(6).enumerate() {
        let name = path.rsplit('/').next().unwrap_or(path);
        let p = path.clone();
        chips = chips.child(
            row()
                .key(format!("files-recent-{i}"))
                .h(22.0)
                .px(7.0)
                .gap(4.0)
                .center_y()
                .radius(t.btn_radius - 1.0)
                .fill(Color::WHITE.alpha(0.06))
                .hover(Color::WHITE.alpha(0.11))
                .role("button")
                .label(format!("Open recent file {path}"))
                .help(path.clone())
                .focusable(true)
                .on_press(move |s: &mut App| s.open_file(&p))
                .child(icon(&ic::CLOCK, 10.5).color(t.text3))
                .child(text(clip(name, 22)).font(t.font_small()).color(t.text2)),
        );
    }
    row()
        .key("files-recent-strip")
        .w_full()
        .px(8.0)
        .py(4.0)
        .scroll_x()
        .child(chips)
}

/// Ranked flat list of fuzzy-matched files (virtualized for instant rendering).
fn fuzzy_results_view(s: &App, t: &Theme) -> El {
    let hits_len = s.browse.filter_hits.len();
    if hits_len == 0 {
        return note(
            t,
            "files-fuzzy-empty",
            format!("No files match “{}”.", s.browse.filter.text.trim()),
        );
    }
    let row_h = if t.mac() { 32.0 } else { 36.0 };
    let t2 = t.clone();
    let list = col()
        .key("files-fuzzy-list")
        .w_full()
        .px(6.0)
        .py(4.0)
        .role("listbox")
        .label("Matching files")
        .virtual_rows(
            hits_len,
            row_h,
            |_: &App, i| Cow::Owned(format!("fuzzy-{i}")),
            move |s: &App, i: usize| {
                let Some(hit) = s.browse.filter_hits.get(i) else { return el() };
                let Some(entry) = s.browse.path_index.get(hit.path_idx) else { return el() };
                let picked = i == s.browse.filter_sel;
                let path = entry.path.clone();
                let (dir, name) = match path.rsplit_once('/') {
                    Some((d, n)) => (d, n),
                    None => ("", path.as_str()),
                };
                let name_off = if dir.is_empty() { 0 } else { dir.len() + 1 };
                let hl = t2.accent.alpha(0.32);
                let name_hls: Vec<TextHighlight> = hit
                    .ranges
                    .iter()
                    .filter_map(|r| {
                        let a = r.start.max(name_off).saturating_sub(name_off);
                        let b = r.end.min(path.len()).saturating_sub(name_off);
                        (a < b && b <= name.len()).then(|| TextHighlight::new(a..b, hl))
                    })
                    .collect();
                let dir_hls: Vec<TextHighlight> = if dir.is_empty() {
                    Vec::new()
                } else {
                    hit.ranges
                        .iter()
                        .filter_map(|r| {
                            let a = r.start.min(dir.len());
                            let b = r.end.min(dir.len());
                            (a < b).then(|| TextHighlight::new(a..b, hl))
                        })
                        .collect()
                };
                let glyph = if crate::files::formats::is_raster_image_path(&path) || path.ends_with(".svg") {
                    &ic::IMAGE
                } else {
                    &ic::DOC
                };
                let change = s.browse.counts.get(&path).copied();
                let open_path = path.clone();
                let mut r = row()
                    .w_full()
                    .h(row_h)
                    .px(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(t2.row_radius)
                    .role("option")
                    .label(path.clone())
                    .on_press(move |s: &mut App| s.open_file(&open_path))
                    .child(icon(glyph, 13.0).color(if picked { t2.text } else { t2.text2 }))
                    .child(
                        text(name.to_string())
                            .font(TextStyle::new(t2.fs, MEDIUM))
                            .color(t2.text)
                            .text_highlights(name_hls)
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    );
                if !dir.is_empty() {
                    r = r.child(
                        text(dir.to_string())
                            .font(t2.font_small())
                            .color(t2.text3)
                            .text_highlights(dir_hls)
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    );
                }
                r = r.child(el().grow(1.0));
                if let Some(c) = change {
                    if c.added + c.removed > 0 {
                        r = r.child(
                            text(format!("+{} −{}", c.added, c.removed))
                                .font(TextStyle::new(t2.fs_mono_small, 400.0).mono())
                                .color(t2.text2),
                        );
                    } else if c.new {
                        r = r.child(text("New").font(t2.font_small()).color(t2.ok));
                    }
                }
                if picked {
                    r.fill(t2.row_selected)
                } else {
                    r.hover(t2.row_hover)
                }
            },
        );
    col()
        .key("files-fuzzy-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
}

// ---- Workspace Code Search view (`session.file_search`) ----------------------------------

fn workspace_search_view(s: &App, t: &Theme, k: &Kit) -> El {
    let ws = &s.browse.search;
    let query_input = TextInput::new(&ws.query)
        .placeholder("Search code across files…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut App| &mut s.browse.search.query)
        .on_change(|s: &mut App, _| s.schedule_file_search())
        .on_submit(|s: &mut App, _| s.run_file_search_now())
        .build(k)
        .key("files-search-input")
        .grow(1.0)
        .min_w(0.0);

    let case_btn = toggle_chip(t, "Aa", "Match Case", "files-search-case", ws.case_sensitive, |s, _| {
        s.browse.search.case_sensitive = !s.browse.search.case_sensitive;
        s.run_file_search_now();
    });
    let regex_btn = toggle_chip(t, ".*", "Use Regular Expression", "files-search-regex", ws.regex, |s, _| {
        s.browse.search.regex = !s.browse.search.regex;
        s.run_file_search_now();
    });

    let path_input = TextInput::new(&ws.path_filter)
        .placeholder("Filter paths (e.g. *.rs, desktop/)")
        .leading_icon(&ic::FILTER)
        .clear_button()
        .on_edit(|s: &mut App| &mut s.browse.search.path_filter)
        .on_change(|s: &mut App, _| s.schedule_file_search())
        .on_submit(|s: &mut App, _| s.run_file_search_now())
        .build(k)
        .key("files-search-path")
        .w_full();

    let controls = col()
        .key("files-search-controls")
        .w_full()
        .px(8.0)
        .pt(8.0)
        .pb(6.0)
        .gap(6.0)
        .border_sides([0.0, 0.0, if t.mac() { 0.5 } else { 1.0 }, 0.0], t.sep)
        .child(row().w_full().gap(5.0).center_y().child(query_input).child(case_btn).child(regex_btn))
        .child(path_input);

    let results = match &ws.load {
        Load::Idle => note(
            t,
            "files-search-note",
            "Type to search code across the session's files.",
        ),
        Load::Loading if ws.matches.is_empty() => note(t, "files-search-note", "Searching…"),
        Load::Failed(e) => note(t, "files-search-note", format!("Search error: {e}")),
        Load::Ready if ws.matches.is_empty() => note(
            t,
            "files-search-note",
            format!("No matches for “{}”.", ws.query.text.trim()),
        ),
        Load::Ready | Load::Loading => {
            let status_text = format!(
                "{}{} match{} in {} file{} · {} ms",
                ws.matches.len(),
                if ws.truncated { "+" } else { "" },
                if ws.matches.len() == 1 && !ws.truncated { "" } else { "es" },
                ws.groups.len(),
                if ws.groups.len() == 1 { "" } else { "s" },
                ws.elapsed_ms,
            );
            let mut status_row = row()
                .key("files-search-status")
                .w_full()
                .px(10.0)
                .py(5.0)
                .gap(6.0)
                .center_y()
                .child(text(status_text).font(t.font_small()).color(t.text2));
            if ws.load == Load::Loading {
                status_row = status_row.child(
                    icon(&ic::SPINNER, 11.0)
                        .color(t.text2)
                        .looping(rune::LoopSpec::rotation(0.9)),
                );
            }

            let hl_color = t.warn.alpha(0.32);
            let mut list = col().key("files-search-results").w_full().px(6.0).pb(12.0).gap(6.0);
            for (gi, g) in ws.groups.iter().enumerate() {
                let (dir, name) = match g.path.rsplit_once('/') {
                    Some((d, n)) => (d, n),
                    None => ("", g.path.as_str()),
                };
                let open_header_path = g.path.clone();
                let mut header = row()
                    .key(format!("search-group-{gi}"))
                    .w_full()
                    .px(6.0)
                    .py(4.0)
                    .gap(6.0)
                    .center_y()
                    .radius(t.row_radius)
                    .hover(t.row_hover)
                    .on_press(move |s: &mut App| s.open_file(&open_header_path))
                    .child(icon(&ic::DOC, 12.0).color(t.text2))
                    .child(text(name.to_string()).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text));
                if !dir.is_empty() {
                    header = header.child(
                        text(dir.to_string())
                            .font(t.font_small())
                            .color(t.text3)
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    );
                }
                header = header.child(el().grow(1.0)).child(
                    row()
                        .h(16.0)
                        .px(5.0)
                        .center()
                        .radius(8.0)
                        .fill(Color::WHITE.alpha(0.08))
                        .child(
                            text(g.match_indices.len().to_string())
                                .font(TextStyle::new(10.0, MEDIUM))
                                .color(t.text2),
                        ),
                );

                let mut group_col = col().w_full().gap(1.0).child(header);
                for &mi in &g.match_indices {
                    let m = &ws.matches[mi];
                    let path = m.path.clone();
                    let line_no = m.line as usize;
                    let mut hls = Vec::new();
                    let (ms, me) = (m.match_start as usize, m.match_end as usize);
                    if ms < me && me <= m.text.len() && m.text.is_char_boundary(ms) && m.text.is_char_boundary(me) {
                        hls.push(TextHighlight::new(ms..me, hl_color));
                    }
                    let hit_row = row()
                        .key(format!("search-hit-{mi}"))
                        .w_full()
                        .pl(18.0)
                        .pr(8.0)
                        .py(3.5)
                        .gap(8.0)
                        .center_y()
                        .radius(t.row_radius)
                        .role("button")
                        .label(format!("{}:{}", m.path, m.line))
                        .hover(t.row_hover)
                        .press(Color::WHITE.alpha(0.10))
                        .on_press(move |s: &mut App| s.open_file_at(&path, Some(line_no)))
                        .child(
                            text(m.line.to_string())
                                .font(TextStyle::new(t.fs_mono_small, 400.0).mono())
                                .color(t.text3)
                                .w(36.0)
                                .align(Align::End),
                        )
                        .child(
                            text(m.text.clone())
                                .font(TextStyle::new(t.fs_mono_small, 400.0).mono())
                                .color(t.text)
                                .text_highlights(hls)
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        );
                    group_col = group_col.child(hit_row);
                }
                list = list.child(group_col);
            }

            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(status_row)
                .child(
                    col()
                        .key("files-search-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec { stick_bottom: false })
                        .child(list),
                )
        }
    };

    col()
        .key("files-search-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(controls)
        .child(results)
}

// ---- Open file toolbar, Find bar & Go-to-Line bar ----------------------------------------

fn file_bar(s: &App, t: &Theme, open: &OpenFile) -> El {
    let (dir, name) = match open.path.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n.to_string()),
        None => (String::new(), open.path.clone()),
    };

    let meta = match &open.load {
        Load::Ready => match open.format {
            FileFormat::Image { .. } => {
                let dims = open
                    .image
                    .as_ref()
                    .and_then(|img| img.size())
                    .map(|[w, h]| format!("{w} × {h} · "))
                    .unwrap_or_default();
                format!("{dims}{} · {}", open.format.badge(&open.path), size_label(open.size))
            }
            FileFormat::Binary => format!("{} · {}", open.mime, size_label(open.size)),
            FileFormat::Csv { .. } if open.view_mode == ViewMode::Preview => {
                if let Some(tbl) = &open.csv {
                    format!(
                        "{} rows × {} cols · {}",
                        tbl.rows.len(),
                        tbl.headers.len(),
                        open.format.badge(&open.path)
                    )
                } else {
                    open.format.badge(&open.path).to_string()
                }
            }
            _ => {
                let n = open.active_line_count();
                let lines = if n == 1 { "1 line".to_string() } else { format!("{n} lines") };
                match open.lang {
                    Some(l) => format!("{lines} · {l}"),
                    None => lines,
                }
            }
        },
        _ => String::new(),
    };

    // Back to tree button (`file-back` key preserved for keyboard & tests).
    let back_tree = t
        .icon_action(&ic::CHEVRON_L, "Back to Files", |s: &mut App, tx: &mut Tx| {
            s.close_file();
            tx.focus("files-tree", false);
        })
        .key("file-back");

    // Back / Forward open-file history controls (only shown once history has >1 entry).
    let has_hist = s.browse.nav_history.len() > 1;
    let can_back = s.browse.can_nav_back();
    let can_fwd = s.browse.can_nav_forward();

    let mut bar = strip(t).key("file-bar").px(6.0).gap(4.0).child(back_tree);
    if has_hist {
        let b = t
            .icon_action(&ic::UNDO, "Previous File (History)", |s: &mut App, _: &mut Tx| s.nav_back())
            .key("file-nav-back");
        let b = if can_back { b } else { b.disabled(true).opacity(0.35) };
        let f = t
            .icon_action(&ic::CHEVRON_R, "Next File (History)", |s: &mut App, _: &mut Tx| s.nav_forward())
            .key("file-nav-forward");
        let f = if can_fwd { f } else { f.disabled(true).opacity(0.35) };
        bar = bar.child(b).child(f);
    }

    let path_el = row()
        .key("file-path")
        .min_w(0.0)
        .shrink()
        .child(text(dir).font(t.font()).color(t.text2).truncate().shrink().min_w(0.0))
        .child(text(name).font(TextStyle { weight: MEDIUM, ..t.font() }).color(t.text));

    let meta_el = if open.has_text_lines() {
        row()
            .key("file-meta")
            .px(5.0)
            .py(2.0)
            .radius(4.0)
            .role("button")
            .label(format!("{meta} — Jump to Line"))
            .help("Click to jump to a line (Ctrl+G)")
            .hover(t.row_hover)
            .on_press(|s: &mut App, tx: &mut Tx| s.open_goto_line(tx))
            .child(text(meta).font(t.font_small()).color(t.text2))
    } else {
        row()
            .key("file-meta")
            .child(text(meta).font(t.font_small()).color(t.text2))
    };

    bar = bar.child(path_el).child(meta_el).child(el().grow(1.0));

    // Format Preview / Source toggle when applicable.
    let show_toggle = open.load == Load::Ready
        && open.format.has_toggle()
        && (open.format != FileFormat::Json || open.pretty_text.is_some())
        && (open.format != FileFormat::Binary || open.hex_preview.is_some());
    if show_toggle {
        let (prev_lbl, src_lbl) = open.format.mode_labels();
        let is_prev = open.view_mode == ViewMode::Preview;
        let toggle = row()
            .key("file-mode-toggle")
            .gap(2.0)
            .padding(2.0)
            .radius(t.btn_radius)
            .fill(Color::WHITE.alpha(0.06))
            .role("radiogroup")
            .label("File view mode")
            .child(text_pill(t, prev_lbl, "file-mode-preview", is_prev, |s, _| {
                s.set_file_view_mode(ViewMode::Preview)
            }))
            .child(text_pill(t, src_lbl, "file-mode-source", !is_prev, |s, _| {
                s.set_file_view_mode(ViewMode::Source)
            }));
        bar = bar.child(toggle);
    }

    // Find in file button.
    if open.has_text_lines() {
        let find_btn = t
            .icon_action(&ic::SEARCH, "Find in File", |s: &mut App, tx: &mut Tx| {
                if s.browse.open().is_some_and(|f| f.find.open) {
                    s.close_file_find();
                } else {
                    s.open_file_find(tx);
                }
            })
            .key("file-find-toggle");
        bar = bar.child(if open.find.open {
            find_btn.fill(Color::WHITE.alpha(0.12))
        } else {
            find_btn
        });
    }

    // Open externally button (available for every loaded file!).
    if open.load == Load::Ready {
        let ext_path = open.path.clone();
        bar = bar.child(
            t.icon_action(&ic::EXTERNAL, "Open in System App", move |s: &mut App, _: &mut Tx| {
                s.open_file_externally(&ext_path, false)
            })
            .key("file-open-external"),
        );
    }

    if s.host_has_review() {
        let cpath = open.path.clone();
        bar = bar.child(
            t.icon_action(&ic::BUBBLE, "Add Review Comment", move |s: &mut App, _: &mut Tx| {
                s.begin_review_comment(&cpath, 0, None);
            })
            .key("file-comment"),
        );
    }

    if s.browse.diff.file_index(&open.path).is_some() {
        let path = open.path.clone();
        bar = bar.child(
            row()
                .key("file-show-changes")
                .h(if t.mac() { 24.0 } else { 28.0 })
                .px(8.0)
                .center_y()
                .radius(t.btn_radius)
                .role("button")
                .label("Show Changes")
                .focusable(true)
                .fill(Color::WHITE.alpha(0.08))
                .hover(Color::WHITE.alpha(0.12))
                .on_press(move |s: &mut App, tx: &mut Tx| s.show_file_changes(&path, tx))
                .child(text("Show Changes").font(t.font_small()).color(t.text)),
        );
    }
    bar
}

fn find_bar(t: &Theme, k: &Kit, open: &OpenFile) -> El {
    let f = &open.find;
    let count_label = if let Some(err) = &f.error {
        err.clone()
    } else if f.query.text.is_empty() {
        String::new()
    } else if f.matches.is_empty() {
        "No matches".to_string()
    } else {
        format!("{} of {}", f.current + 1, f.matches.len())
    };
    let count_color = if f.error.is_some() || (!f.query.text.is_empty() && f.matches.is_empty()) {
        t.danger
    } else {
        t.text2
    };

    let field = TextInput::new(&f.query)
        .placeholder("Find in file…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut App| s.browse.active_find_query_mut())
        .on_change(|s: &mut App, _| s.file_find_changed())
        .on_key(|s: &mut App, ev: &KeyEvent, _| match ev.key {
            Key::Escape => {
                s.close_file_find();
                true
            }
            Key::Enter => {
                s.file_find_step(!ev.mods.shift);
                true
            }
            Key::Down if ev.mods == Mods::default() => {
                s.file_find_step(true);
                true
            }
            Key::Up if ev.mods == Mods::default() => {
                s.file_find_step(false);
                true
            }
            _ => false,
        })
        .build(k)
        .key("file-find-input")
        .grow(1.0)
        .min_w(0.0);

    let case_btn = toggle_chip(t, "Aa", "Match Case", "file-find-case", f.case_sensitive, |s, _| {
        if let Some(o) = s.browse.open_mut() {
            o.find.case_sensitive = !o.find.case_sensitive;
        }
        s.file_find_changed();
    });
    let regex_btn = toggle_chip(t, ".*", "Use Regular Expression", "file-find-regex", f.regex, |s, _| {
        if let Some(o) = s.browse.open_mut() {
            o.find.regex = !o.find.regex;
        }
        s.file_find_changed();
    });
    let prev_btn = t
        .icon_act(&ic::CHEVRON_UP, "Previous Match (Shift+Enter)", |s| s.file_find_step(false))
        .key("file-find-prev");
    let next_btn = t
        .icon_act(&ic::CHEVRON_DOWN, "Next Match (Enter)", |s| s.file_find_step(true))
        .key("file-find-next");
    let close_btn = t
        .icon_act(&ic::CLOSE, "Close Find (Esc)", |s| s.close_file_find())
        .key("file-find-close");

    let mut bar = row()
        .key("file-find-bar")
        .w_full()
        .px(8.0)
        .py(5.0)
        .gap(5.0)
        .center_y()
        .fill(Color::BLACK.alpha(0.10))
        .border_sides([0.0, 0.0, if t.mac() { 0.5 } else { 1.0 }, 0.0], t.sep)
        .child(field)
        .child(case_btn)
        .child(regex_btn);
    if !count_label.is_empty() {
        bar = bar.child(
            text(clip(&count_label, 36))
                .key("file-find-count")
                .font(t.font_small())
                .color(count_color),
        );
    }
    bar.child(prev_btn).child(next_btn).child(close_btn)
}

fn goto_bar(t: &Theme, open: &OpenFile) -> El {
    let total = open.active_line_count();
    let input = rune::text_input(&open.goto_input, t.font())
        .single_line()
        .key("file-goto-input")
        .label("Jump to line number")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder(format!("Line number (1–{total})…"), t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| s.browse.active_goto_input_mut())
        .on_input_key(|s: &mut App, ev: &KeyEvent, _| match ev.key {
            Key::Escape => {
                s.close_goto_line();
                true
            }
            Key::Enter => {
                s.submit_goto_line();
                true
            }
            _ => false,
        });

    let field = row()
        .w(200.0)
        .h(if t.mac() { 24.0 } else { 30.0 })
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(t.field)
        .border(0.5, t.field_border)
        .child(text(":").font(t.font_mono()).color(t.accent_text))
        .child(input);

    row()
        .key("file-goto-bar")
        .w_full()
        .px(8.0)
        .py(5.0)
        .gap(6.0)
        .center_y()
        .fill(Color::BLACK.alpha(0.10))
        .border_sides([0.0, 0.0, if t.mac() { 0.5 } else { 1.0 }, 0.0], t.sep)
        .child(text("Go to line").font(t.font_small()).color(t.text2))
        .child(field)
        .child(t.small_button("Jump", |s| s.submit_goto_line()).key("file-goto-submit"))
        .child(el().grow(1.0))
        .child(t.icon_act(&ic::CLOSE, "Close (Esc)", |s| s.close_goto_line()).key("file-goto-close"))
}

// ---- Rich file body dispatch -------------------------------------------------------------

fn file_view(s: &App, t: &Theme, k: &Kit, open: &OpenFile) -> El {
    match &open.load {
        Load::Idle | Load::Loading => return note(t, "file-note", "Loading…"),
        Load::Failed(e) => return note(t, "file-note", format!("Could not open this file: {e}")),
        Load::Ready => {}
    }

    match open.format {
        FileFormat::Image { svg: false } => image_file_view(t, k, open),
        FileFormat::Image { svg: true } if open.view_mode == ViewMode::Preview => image_file_view(t, k, open),
        FileFormat::Markdown if open.view_mode == ViewMode::Preview => markdown_file_view(t, k, open),
        FileFormat::Mermaid if open.view_mode == ViewMode::Preview => mermaid_file_view(t, k, open),
        FileFormat::Csv { .. } if open.view_mode == ViewMode::Preview => csv_file_view(t, open),
        FileFormat::Binary => binary_file_view(s, t, open),
        _ => code_file_view(s, t, k, open),
    }
}

// ---- Image viewer (`ImagePane` with spring zoom/pan + fullscreen lightbox) ---------------

fn image_file_view(t: &Theme, k: &Kit, open: &OpenFile) -> El {
    if open.image_loading {
        return note(t, "file-image-loading", "Loading image…");
    }
    if let Some(err) = &open.image_error {
        return binary_fallback_card(t, open, Some(err.as_str()));
    }
    let Some(img) = &open.image else {
        return binary_fallback_card(t, open, Some("Update the host to preview binary images."));
    };
    if let Some(err) = img.error() {
        return binary_fallback_card(t, open, Some(&format!("Could not decode image: {err}")));
    }
    let Some([w, h]) = img.size() else {
        return note(t, "file-image-decoding", "Decoding image…");
    };

    let bg = if open.light_canvas {
        Color::srgba_u8(232, 232, 236, 255)
    } else {
        Color::srgba_u8(20, 20, 24, 255)
    };
    let level = open.zoom.level();
    let lb_path = open.path.clone();

    let zoom_bar = row()
        .key("file-image-zoom-bar")
        .w_full()
        .h(if t.mac() { 32.0 } else { 36.0 })
        .px(10.0)
        .gap(6.0)
        .center_y()
        .fill(Color::BLACK.alpha(0.14))
        .border_sides([0.0, 0.0, if t.mac() { 0.5 } else { 1.0 }, 0.0], t.sep)
        .child(
            t.icon_action(&ic::MINUS_SMALL, "Zoom Out", |s: &mut App, tx: &mut Tx| {
                s.browse.active_zoom_mut().zoom_out(tx);
            })
            .key("file-zoom-out"),
        )
        .child(
            row()
                .key("file-zoom-fit")
                .h(22.0)
                .px(7.0)
                .center()
                .radius(4.0)
                .role("button")
                .label("Fit to pane")
                .help("Reset zoom to fit")
                .hover(t.row_hover)
                .on_press(|s: &mut App, tx: &mut Tx| s.browse.active_zoom_mut().fit(tx))
                .child(text(format!("{level}%")).font(t.font_mono()).color(t.text)),
        )
        .child(
            t.icon_action(&ic::PLUS_SMALL, "Zoom In", |s: &mut App, tx: &mut Tx| {
                s.browse.active_zoom_mut().zoom_in(tx);
            })
            .key("file-zoom-in"),
        )
        .child(
            t.small_button_tx("100%", |s: &mut App, tx: &mut Tx| {
                s.browse.active_zoom_mut().actual_size(tx);
            })
            .key("file-zoom-actual"),
        )
        .child(el().grow(1.0))
        .child(
            t.small_button(if open.light_canvas { "Dark BG" } else { "Light BG" }, |s: &mut App| {
                if let Some(o) = s.browse.open_mut() {
                    o.light_canvas = !o.light_canvas;
                }
            })
            .key("file-zoom-bg"),
        )
        .child(
            t.icon_action(&ic::EXPAND, "Full Screen", move |s: &mut App, _: &mut Tx| {
                s.browse.lightbox_zoom.reset();
                s.browse.image_lightbox = Some(lb_path.clone());
            })
            .key("file-image-expand"),
        );

    let picture = el()
        .key("file-image-pixels")
        .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
        .role("img")
        .label(open.path.clone());

    let pane = Preview::pane(
        |s: &mut App| s.browse.active_zoom_mut(),
        [w as f32, h as f32],
        picture,
    )
    .key("file-image-pane")
    .padding(16.0)
    .radius(4.0)
    .backdrop_fill(bg)
    .label(open.path.clone())
    .build_auto(&open.zoom, k, false);

    col()
        .key("file-image-view")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(zoom_bar)
        .child(pane)
}

/// Full-window zoomable lightbox for an open file image (mounted in `view::view`).
pub fn image_lightbox(s: &App, _t: &Theme, k: &Kit) -> Option<El> {
    let path = s.browse.image_lightbox.as_ref()?;
    let open = s.browse.tab_by_path(path)?;
    let img = open.image.as_ref()?;
    let [w, h] = img.size()?;
    let name = open.path.rsplit('/').next().unwrap_or(&open.path);
    let picture = el()
        .key("file-lightbox-pixels")
        .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
        .role("img")
        .label(open.path.clone());
    let title = text(format!("{name} · {w} × {h} · {}", size_label(open.size)))
        .font(TextStyle::new(13.0, MEDIUM))
        .color(Color::WHITE.alpha(0.9));
    Some(
        Preview::new(
            |s: &mut App| &mut s.browse.lightbox_zoom,
            [w as f32, h as f32],
            picture,
        )
        .leading(title)
        .label(open.path.clone())
        .on_close(|s: &mut App, _: &mut Tx| s.browse.image_lightbox = None)
        .build_auto(&s.browse.lightbox_zoom, k, false)
        .key("file-image-lightbox"),
    )
}

// ---- Markdown preview --------------------------------------------------------------------

fn markdown_file_view(t: &Theme, k: &Kit, open: &OpenFile) -> El {
    let st = MarkdownStyle::from_kit(k).text(t.text);
    let t_alert = t.clone();
    let t_diag = t.clone();
    let t_code = t.clone();
    let md = Markdown::new(open.raw_text.as_ref())
        .style(st)
        .alerts(true)
        .alert_title(move |title, kind| crate::rich::alert_title_view(title, kind, &t_alert))
        .alert_title_key(t.look as u8)
        .selectable(true)
        .scroll_wide(true)
        .wrap_anywhere(true)
        .code_frame(move |card, c| {
            if c.open {
                return card;
            }
            let code = c.source.to_string();
            let copy = crate::session::copy_chip("Copy code", &t_code)
                .key("md-file-copy")
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    tx.copy(code.clone());
                    s.notice = Some("Copied".into());
                });
            el().w_full().child(card).child(copy.pin(None, Some(6.0), Some(6.0), None))
        })
        .diagram_frame(move |card, d| {
            if d.open {
                return col().w_full().child(card);
            }
            let src_expand = d.source.to_string();
            let expand = t_diag
                .icon_action(&ic::EXPAND, "Expand diagram", move |s: &mut App, _: &mut Tx| {
                    s.viewing_diagram = Some((String::new(), 0, src_expand.clone()));
                })
                .key(format!("file-md-diag-{}", d.index));
            el().w_full().child(card).child(expand.pin(None, Some(6.0), Some(6.0), None))
        })
        .on_link(|s: &mut App, url: &str| {
            if url.starts_with("http://") || url.starts_with("https://") {
                s.open_queue.push(url.to_string());
            } else {
                // Relative link inside the repo: open that file in a tab if listed.
                let clean = url.split('#').next().unwrap_or(url).trim_start_matches("./");
                if !clean.is_empty() && s.browse.paths.iter().any(|p| p == clean) {
                    s.open_file(clean);
                }
            }
        })
        .build(k);

    let mut view = col()
        .key("file-markdown-view")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(18.0)
        .py(14.0)
        .child(md);
    if open.truncated {
        view = view.child(
            row()
                .key("file-truncated")
                .w_full()
                .pt(10.0)
                .child(text(format!("Showing the first 1 MB of {}.", size_label(open.size))).font(t.font_small()).color(t.warn)),
        );
    }
    view
}

// ---- Mermaid file preview ----------------------------------------------------------------

fn mermaid_file_view(t: &Theme, k: &Kit, open: &OpenFile) -> El {
    let md_style = MarkdownStyle::from_kit(k).text(t.text);
    let src_expand = open.raw_text.to_string();
    let expand_btn = t
        .small_button("Expand Diagram", move |s: &mut App| {
            s.viewing_diagram = Some((String::new(), 0, src_expand.clone()));
        })
        .key("file-mermaid-expand");

    let stage = match rune_kit::mermaid::drawing(open.raw_text.as_ref(), &md_style, 860.0) {
        Some(d) => col()
            .padding(16.0)
            .radius(t.card_radius)
            .fill(t.boxed)
            .border(if t.mac() { 0.5 } else { 1.0 }, t.card_border)
            .child(d.el),
        None => col()
            .padding(16.0)
            .gap(8.0)
            .radius(t.card_radius)
            .fill(t.boxed)
            .child(text("Could not render Mermaid diagram; switch to Source to inspect.").font(t.font_small()).color(t.warn)),
    };

    col()
        .key("file-mermaid-view")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_xy()
        .padding(16.0)
        .gap(10.0)
        .child(row().w_full().justify_end().child(expand_btn))
        .child(stage)
}

// ---- CSV / TSV virtualized table view ----------------------------------------------------

fn csv_file_view(t: &Theme, open: &OpenFile) -> El {
    let Some(tbl) = open.csv.clone() else {
        return note(t, "file-note", "This table is empty.");
    };
    if tbl.headers.is_empty() {
        return note(t, "file-note", "This table is empty.");
    }

    let row_h = if t.mac() { 26.0 } else { 30.0 };
    let idx_w = 46.0f32;
    let total_w: f32 = idx_w + tbl.col_widths.iter().sum::<f32>();

    let mut header = row()
        .key("file-csv-header")
        .h(row_h + 2.0)
        .min_w(total_w)
        .fill(Color::WHITE.alpha(0.07))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.sep)
        .child(
            row()
                .w(idx_w)
                .h(row_h + 2.0)
                .px(8.0)
                .center_y()
                .justify_end()
                .border_sides([0.0, 0.5, 0.0, 0.0], t.sep)
                .child(text("#").font(t.font_small()).color(t.text3)),
        );
    for (ci, h) in tbl.headers.iter().enumerate() {
        let w = tbl.col_widths.get(ci).copied().unwrap_or(120.0);
        header = header.child(
            row()
                .w(w)
                .h(row_h + 2.0)
                .px(8.0)
                .center_y()
                .border_sides([0.0, 0.5, 0.0, 0.0], t.sep)
                .child(text(h.clone()).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text).truncate()),
        );
    }

    let t2 = t.clone();
    let tbl_rows = tbl.clone();
    let body_list = col()
        .key("file-csv-rows")
        .min_w(total_w)
        .role("table")
        .label(open.path.clone())
        .virtual_rows(
            tbl.rows.len(),
            row_h,
            |_: &App, i| Cow::Owned(format!("csv-r{i}")),
            move |_: &App, i: usize| {
                let Some(cells) = tbl_rows.rows.get(i) else { return el() };
                let mut r = row()
                    .h(row_h)
                    .min_w(total_w)
                    .border_sides([0.0, 0.0, 0.5, 0.0], t2.sep.alpha(0.6))
                    .child(
                        row()
                            .w(idx_w)
                            .h(row_h)
                            .px(8.0)
                            .center_y()
                            .justify_end()
                            .border_sides([0.0, 0.5, 0.0, 0.0], t2.sep)
                            .child(text((i + 1).to_string()).font(t2.font_mono()).color(t2.text3)),
                    );
                if i % 2 == 1 {
                    r = r.fill(Color::WHITE.alpha(0.02));
                }
                for (ci, cell) in cells.iter().enumerate() {
                    let w = tbl_rows.col_widths.get(ci).copied().unwrap_or(120.0);
                    let display = cell.replace('\n', " ");
                    r = r.child(
                        row()
                            .w(w)
                            .h(row_h)
                            .px(8.0)
                            .center_y()
                            .border_sides([0.0, 0.5, 0.0, 0.0], t2.sep.alpha(0.5))
                            .child(
                                text(display)
                                    .font(t2.font_small())
                                    .color(t2.text)
                                    .selectable(true)
                                    .truncate(),
                            ),
                    );
                }
                r
            },
        );

    let scroll = col()
        .key(format!("file-csv-scroll-{}", open.path))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_xy()
        .child(header)
        .child(body_list);

    let mut view = col().key("file-csv-view").w_full().grow(1.0).min_h(0.0).child(scroll);
    if tbl.truncated_rows {
        view = view.child(
            row()
                .key("file-csv-truncated")
                .w_full()
                .px(12.0)
                .py(6.0)
                .child(
                    text(format!("Showing the first {} rows. Switch to Source to inspect raw text.", tbl.rows.len()))
                        .font(t.font_small())
                        .color(t.warn),
                ),
        );
    }
    view
}

// ---- Binary fallback & Hex view ----------------------------------------------------------

fn binary_file_view(_s: &App, t: &Theme, open: &OpenFile) -> El {
    if open.view_mode == ViewMode::Source {
        if let Some(hex) = &open.hex_preview {
            return col()
                .key("file-hex-view")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .scroll_xy()
                .padding(14.0)
                .gap(8.0)
                .child(
                    text(format!(
                        "Hex preview (first {} of {})",
                        size_label((open.size).min(crate::files::formats::HEX_PREVIEW_BYTES as u64)),
                        size_label(open.size)
                    ))
                    .font(t.font_small())
                    .color(t.text2),
                )
                .child(text(hex.as_ref().to_string()).font(t.font_mono()).color(t.text).selectable(true));
        }
    }
    binary_fallback_card(t, open, None)
}

fn binary_fallback_card(t: &Theme, open: &OpenFile, detail: Option<&str>) -> El {
    let name = open.path.rsplit('/').next().unwrap_or(&open.path);
    let p_open = open.path.clone();
    let p_rev = open.path.clone();
    let open_label = if open.external_loading {
        "Opening…"
    } else {
        "Open in System App"
    };
    let mut actions = row()
        .gap(8.0)
        .center_y()
        .child(
            t.button(open_label, Btn::Primary, None, move |s: &mut App| {
                s.open_file_externally(&p_open, false)
            })
            .key("file-binary-open"),
        )
        .child(
            t.button(
                if t.mac() { "Reveal in Finder" } else { "Show in Folder" },
                Btn::Default,
                None,
                move |s: &mut App| s.open_file_externally(&p_rev, true),
            )
            .key("file-binary-reveal"),
        );
    if open.hex_preview.is_some() {
        actions = actions.child(
            t.button("Hex Preview", Btn::Default, None, |s: &mut App| {
                s.set_file_view_mode(ViewMode::Source)
            })
            .key("file-binary-hex"),
        );
    }

    let mut card = col()
        .key("file-binary-card")
        .max_w(420.0)
        .padding(20.0)
        .gap(10.0)
        .items_center()
        .radius(t.card_radius)
        .fill(t.boxed)
        .border(if t.mac() { 0.5 } else { 1.0 }, t.card_border)
        .child(icon(&ic::DOC, 26.0).color(t.text2))
        .child(text(clip(name, 48)).font(TextStyle::new(t.fs, MEDIUM)).color(t.text))
        .child(
            text(format!("Binary file · {} · {}", open.mime, size_label(open.size)))
                .font(t.font_small())
                .color(t.text2)
                .align(Align::Center),
        );
    if let Some(msg) = detail {
        card = card.child(text(msg.to_string()).font(t.font_small()).color(t.warn).wrap_anywhere().align(Align::Center));
    }
    card = card.child(actions);

    col()
        .key("file-note")
        .w_full()
        .grow(1.0)
        .center()
        .px(24.0)
        .child(card)
}

// ---- Code view (virtualized rows, syntax colours, find highlights, jump highlight) -------

fn code_file_view(s: &App, t: &Theme, k: &Kit, open: &OpenFile) -> El {
    let (_, lines, _, columns) = open.active_code();
    if lines.is_empty() {
        return note(t, "file-note", "This file is empty.");
    }
    let line_count = lines.len();
    let font = t.font_mono();
    let lh = font.line_height;
    let adv = rune::text::advance("MMMMMMMMMM", font) / 10.0;
    let adv = if adv > 1.0 { adv } else { font.size * 0.6 };
    let digits = line_count.to_string().len().max(2);
    let gutter = ((digits + 2) as f32 * adv).ceil();
    let width = gutter + ((columns + 2) as f32 * adv).ceil();
    let theme = SyntaxTheme::from_kit(k);
    let (ink, faint, accent_text, row_hover) = (t.text, t.text3, t.accent_text, t.row_hover);
    let jump_tint = t.accent.alpha(0.14);
    let match_bg = t.warn.alpha(0.28);
    let active_match_bg = t.warn.alpha(0.62);
    let path = open.path.clone();
    let can_review = s.host_has_review();
    let commented: HashSet<u32> = s
        .files_session()
        .map(|sess| {
            s.session_review_pins(&sess.session_id)
                .iter()
                .filter(|p| p.path == open.path && p.status != ReviewPinStatus::Applied && p.start_line > 0)
                .map(|p| p.start_line)
                .collect()
        })
        .unwrap_or_default();

    let build = move |s: &App, i: usize| -> El {
        let Some(f) = s.browse.open().filter(|f| f.path == path) else { return el() };
        let (full_text, lines, _, _) = f.active_code();
        if i >= lines.len() {
            return el();
        }
        let (a, b) = lines[i];
        let line = &full_text[a as usize..b as usize];
        let line_no = (i + 1) as u32;
        let has_comment = commented.contains(&line_no);
        let is_jumped = f.highlight_line == Some(i);

        let mut num = row()
            .w(gutter)
            .h(lh)
            .pr(adv * 1.5)
            .justify_end()
            .center_y()
            .child(
                text(line_no.to_string())
                    .font(font)
                    .color(if has_comment || is_jumped { accent_text } else { faint })
                    .selectable(false),
            );
        if can_review {
            let cpath = path.clone();
            let snip = line.trim().to_string();
            num = num
                .role("button")
                .label(format!("Comment on line {line_no}"))
                .help(format!("Add review comment on line {line_no}"))
                .hover(row_hover)
                .on_press(move |s: &mut App| {
                    s.begin_review_comment(&cpath, line_no, (!snip.is_empty()).then_some(snip.clone()));
                });
        }

        let mut code_el = rich(line.to_string(), f.spans(i, &theme))
            .font(font)
            .color(ink)
            .selectable(true);

        if f.find.open && !f.find.matches.is_empty() {
            let (first_idx, line_ms) = f.find.line_matches(i);
            if !line_ms.is_empty() {
                let hls: Vec<TextHighlight> = line_ms
                    .iter()
                    .enumerate()
                    .filter_map(|(k_idx, m)| {
                        let (ms, me) = (m.start as usize, m.end as usize);
                        (ms < me && me <= line.len() && line.is_char_boundary(ms) && line.is_char_boundary(me))
                            .then(|| {
                                let col = if first_idx + k_idx == f.find.current {
                                    active_match_bg
                                } else {
                                    match_bg
                                };
                                TextHighlight::new(ms..me, col)
                            })
                    })
                    .collect();
                if !hls.is_empty() {
                    code_el = code_el.text_highlights(hls);
                }
            }
        }

        let r = row().h(lh).w_full().child(num).child(code_el);
        if is_jumped {
            r.fill(jump_tint)
        } else {
            r
        }
    };

    let list = col()
        .key("file-rows")
        .w_full()
        .min_w(width)
        .py(6.0)
        .growth(GrowthSpec::default())
        .selection_group(true)
        .role("list")
        .label(open.path.clone())
        .virtual_rows(line_count, lh, |_: &App, i| Cow::Owned(format!("L{i}")), build);
    let scroll = col()
        .key(code_scroll_key(&open.path))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_xy()
        .child(list);
    let mut view = col()
        .key("file-view")
        .dir(rune::Direction::Ltr)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroll);
    if open.truncated {
        view = view.child(
            row()
                .key("file-truncated")
                .w_full()
                .px(12.0)
                .py(6.0)
                .child(
                    text(format!("Showing the first 1 MB of {}.", size_label(open.size)))
                        .font(t.font_small())
                        .color(t.warn),
                ),
        );
    }
    view
}

// ---- Review comment tray -----------------------------------------------------------------

/// Compact PR-style review comment tray shown at the bottom of Changes / Files only
/// when drafting a comment or when queued/applying comments exist for this session.
fn review_tray(s: &App, t: &Theme) -> Option<El> {
    let sid = s.files_session()?.session_id.clone();
    let pins: Vec<&agenthost_proto::ReviewPin> = s
        .session_review_pins(&sid)
        .iter()
        .filter(|p| p.status != ReviewPinStatus::Applied)
        .collect();
    let drafting = s.review_comment_target.as_ref();
    if drafting.is_none() && pins.is_empty() {
        return None;
    }

    let queued_n = pins.iter().filter(|p| p.status == ReviewPinStatus::Queued).count();
    let mut tray = col()
        .key("review-tray")
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .fill(t.sidebar_bottom)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.sep);

    if let Some(target) = drafting {
        let loc = if target.start_line == 0 {
            target.path.clone()
        } else if target.end_line <= target.start_line {
            format!("{}:{}", target.path, target.start_line)
        } else {
            format!("{}:{}-{}", target.path, target.start_line, target.end_line)
        };
        let sid_sub = sid.clone();
        let sid_add = sid.clone();
        let mut editor = col()
            .key("review-comment-editor")
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .radius(t.box_radius)
            .fill(t.boxed)
            .border(0.5, t.accent.alpha(0.45))
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(format!("Comment on {}", clip(&loc, 48)))
                            .font(TextStyle::new(t.fs_small, MEDIUM))
                            .color(t.accent_text)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(t.icon_act(&ic::CLOSE, "Cancel comment", |s: &mut App| s.cancel_review_comment())),
            );
        if let Some(snip) = target.snippet.as_deref().filter(|x| !x.is_empty()) {
            editor = editor.child(
                row()
                    .w_full()
                    .px(8.0)
                    .py(4.0)
                    .radius(t.btn_radius)
                    .fill(t.code_bg)
                    .child(text(clip(snip, 120)).font(t.font_mono()).color(t.text2).truncate()),
            );
        }
        editor = editor.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    t.field_submit(
                        &s.review_comment_note,
                        "Add a review comment…",
                        |s: &mut App| &mut s.review_comment_note,
                        move |s: &mut App, _: &mut Tx| s.submit_review_comment(&sid_sub),
                    )
                    .key("review-comment-input")
                    .grow(1.0)
                    .min_w(0.0),
                )
                .child(
                    t.button("Add", Btn::Primary, None, move |s: &mut App| s.submit_review_comment(&sid_add))
                        .key("review-comment-add"),
                ),
        );
        tray = tray.child(editor);
    }

    if !pins.is_empty() {
        let sid_send = sid.clone();
        let mut head = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text(format!("Review comments ({queued_n})"))
                    .font(TextStyle::new(t.fs_small, MEDIUM))
                    .color(t.text)
                    .grow(1.0),
            );
        if queued_n > 0 {
            let label = format!("Send {queued_n} Comment{}", if queued_n == 1 { "" } else { "s" });
            head = head.child(
                t.button(&label, Btn::Primary, None, move |s: &mut App| s.apply_review_pins(&sid_send))
                    .key("review-send-comments"),
            );
        }
        tray = tray.child(head);

        let mut list = col().key("review-comment-list").w_full().gap(5.0).max_h(160.0);
        for p in pins {
            let loc = if p.start_line == 0 {
                p.path.clone()
            } else if p.end_line <= p.start_line {
                format!("{}:{}", p.path, p.start_line)
            } else {
                format!("{}:{}-{}", p.path, p.start_line, p.end_line)
            };
            let sid_rm = sid.clone();
            let pid_rm = p.pin_id.clone();
            let mut top = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(clip(&loc, 38))
                        .font(TextStyle::new(t.fs_mono_small, 400.0).mono())
                        .color(t.accent_text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                );
            if p.status == ReviewPinStatus::Applying {
                top = top.child(text("Sending…").font(TextStyle::new(10.5, MEDIUM)).color(t.pr));
            } else {
                top = top.child(
                    t.icon_act(&ic::CLOSE, "Remove comment", move |s: &mut App| s.remove_review_pin(&sid_rm, &pid_rm))
                        .key(format!("review-rm-{}", p.pin_id)),
                );
            }
            list = list.child(
                col()
                    .key(format!("review-item-{}", p.pin_id))
                    .w_full()
                    .px(9.0)
                    .py(7.0)
                    .gap(3.0)
                    .radius(t.box_radius)
                    .fill(t.boxed)
                    .border(0.5, t.sep)
                    .child(top)
                    .child(text(&p.note).font(t.font_small()).color(t.text).wrap()),
            );
        }
        tray = tray.child(list.scroll(ScrollSpec { stick_bottom: false }));
    }

    Some(tray)
}
