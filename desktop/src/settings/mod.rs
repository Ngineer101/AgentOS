//! Settings (⌘,) on macOS, Preferences (Ctrl+,) on GNOME: General (host status), Agents,
//! Workspaces, Connectors, Skills, Devices and Archived.
//!
//! They fill the main window while open: a sidebar of the pages in the session sidebar's
//! place, and the page in the rest (nano page "Desktop settings (full window)"). Workspaces,
//! Connectors and Skills are list pages: their list is a second sidebar, and the chosen one
//! has the rest under a toolbar of its own (nano page "Desktop settings v2"). Not a
//! window of their own: Rune windows each own their state, and Settings edits the same
//! state as the main window (it would need a second copy kept in step).


mod agents;
mod archived;
mod connectors;
mod devices;
mod general;
mod skills;
mod usage;
mod workspaces;

pub(crate) use workspaces::pick_workspace_folder;

use crate::icons as ic;
use crate::look::{Theme, MEDIUM};
use crate::model::{App, Tab};
use crate::sheet::scrim;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, Icon, ScrollSpec, TextStyle, Tx};

fn tab_icon(tab: Tab) -> &'static Icon {
    match tab {
        Tab::General => &ic::TAB_GENERAL,
        Tab::Agents => &ic::TAB_AGENTS,
        Tab::Workspaces => &ic::TAB_WORKSPACES,
        Tab::Connectors => &ic::TAB_CONNECTORS,
        Tab::Skills => &ic::TAB_SKILLS,
        Tab::Usage => &ic::TAB_USAGE,
        Tab::Devices => &ic::TAB_DEVICES,
        Tab::Archived => &ic::TAB_ARCHIVED,
    }
}

/// The settings sidebar's width: its pages are short names, and a list page wants the room
/// for its own list beside it.
pub const SIDEBAR_W: f32 = 220.0;
/// The pane's least width: the window is no narrower than the sidebar and this.
const PANE_MIN_W: f32 = 540.0;
/// A pane narrower than this narrows a list page's list.
const NARROW_BELOW: f32 = 688.0;
/// A list page's detail narrower than this puts its side column under the rest.
const TWO_COL_MIN: f32 = 700.0;

/// Leave Settings: back to the window as it was.
pub(crate) fn close(s: &mut App) {
    s.settings = None;
    s.pairing = None;
}

/// A row in the settings sidebar: the session sidebar's nav row, as a tab.
fn page_row(t: &Theme, tb: Tab, on: bool) -> El {
    let mac = t.mac();
    let mut r = row()
        .key(format!("tab-{}", tb.title().to_lowercase()))
        .w_full()
        .h(if mac { 28.0 } else { 34.0 })
        .gap(if mac { 8.0 } else { 10.0 })
        .px(if mac { 10.0 } else { 12.0 })
        .center_y()
        .radius(t.row_radius)
        .role("tab")
        .label(tb.title())
        .checked(on)
        .focusable(true)
        .on_press(move |s: &mut App| s.open_settings(tb))
        .child(row().size(16.0, 16.0).center().child(icon(tab_icon(tb), if mac { 15.0 } else { 16.0 }).color(if on || !mac { t.text } else { t.text2 })))
        .child(text(tb.title()).font(TextStyle { weight: if on && !mac { MEDIUM } else { 400.0 }, ..t.font() }).color(if on && mac { Color::WHITE } else { t.text }).grow(1.0));
    r = if on { r.fill(t.row_selected) } else { r.hover(t.row_hover) };
    r
}

/// The settings sidebar, in the session sidebar's place while Settings is open: the way
/// back, the pages, and the host line.
pub fn sidebar(s: &App, tab: Tab, t: &Theme) -> El {
    let mac = t.mac();
    let mut header = row().key("settings-top").w_full().h(t.toolbar_h).center_y().window_drag();
    let mut pages = col().key("settings-pages").w_full().px(if mac { 10.0 } else { 6.0 }).pb(10.0).gap(if mac { 1.0 } else { 2.0 }).role("tablist").focus_group();
    if mac {
        // The window's traffic lights sit in the header. Back is a row, its key beside it
        // as New Session has ⌘N.
        let back = row()
            .key("settings-back")
            .w_full()
            .h(28.0)
            .gap(8.0)
            .px(10.0)
            .center_y()
            .radius(t.row_radius)
            .role("button")
            .label("Back")
            .help("Back (Esc)")
            .focusable(true)
            .hover(t.row_hover)
            .on_press(close)
            .child(row().size(16.0, 16.0).center().child(icon(&ic::CHEVRON_L, 11.0).color(t.text2)))
            .child(text("Back").font(t.font()).color(t.text).grow(1.0))
            .child(text("esc").font(TextStyle::new(11.0, 400.0)).color(t.text3));
        pages = pages.child(back).child(crate::view::heading(t, "Settings", None));
    } else {
        // An AdwNavigationSplitView's sidebar: back and the title in its header bar.
        header = header
            .px(6.0)
            .gap(2.0)
            .child(t.icon_button(&ic::CHEVRON_L, 12.0, "Back (Esc)", |s, _| close(s)).key("settings-back"))
            .child(row().grow(1.0).min_w(0.0).justify_center().child(text("Preferences").font(TextStyle::new(t.fs, MEDIUM)).color(t.text).truncate()))
            .child(el().w(34.0));
    }
    // Hosts from before skills or usage omit those tabs until updated.
    for tb in Tab::ALL.into_iter().filter(|tb| {
        (*tb != Tab::Skills || s.host_has_skills() || tab == Tab::Skills)
            && (*tb != Tab::Usage || s.host_has_usage() || tab == Tab::Usage)
    }) {
        pages = pages.child(page_row(t, tb, tb == tab));
    }
    let sb = col()
        .key("settings-sidebar")
        .w(SIDEBAR_W)
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(pages))
        .child(crate::view::host_line(s, t));
    if mac { sb.gradient(t.sidebar_top, t.sidebar_bottom).border_sides([0.0, 0.5, 0.0, 0.0], Color::BLACK.alpha(0.6)) } else { sb.fill(t.sidebar_top) }
}

/// What a list page (Workspaces, Connectors, Skills) shows: its list in a second sidebar,
/// and the chosen one in the rest of the window. Each scrolls by itself (nano page
/// "Desktop settings v2").
pub(super) struct ListPage {
    /// At the end of the list's header: a count, or Add.
    head: El,
    filter: El,
    rows: El,
    /// Under the list: why it can't be added to from here.
    note: Option<El>,
    /// A row kept at the foot of the list, whatever is scrolled or filtered.
    pinned: Option<El>,
    /// The toolbar: what is chosen, and what can be done to it.
    title: El,
    actions: Vec<El>,
    body: El,
}

/// How a list page divides the pane: the list's width, and whether the detail has room for
/// its side column beside the rest.
#[derive(Clone, Copy)]
pub(super) struct Lay {
    pub(super) list_w: f32,
    pub(super) two: bool,
}

fn lay(t: &Theme, pane_w: Option<f32>) -> Lay {
    let w = pane_w.unwrap_or(1060.0);
    let list_w = if w < NARROW_BELOW {
        200.0
    } else if t.mac() {
        264.0
    } else {
        280.0
    };
    Lay { list_w, two: w - list_w >= TWO_COL_MIN }
}

/// A page's name in the toolbar, over a line about it.
pub(super) fn title_block(t: &Theme, title: &str, sub: Option<El>) -> El {
    col().min_w(0.0).shrink().child(text(title.to_string()).key("settings-title").font(TextStyle::new(t.fs, MEDIUM).lh((t.fs * 1.2).round())).color(t.text).truncate()).children(sub)
}

pub(super) fn sub_text(t: &Theme, s: impl Into<String>) -> El {
    text(s.into()).font(TextStyle::new(t.fs_small, 400.0).lh((t.fs_small * 1.2).round())).color(t.text2).truncate()
}

/// The pane's toolbar. `centred` is a plain page's on GNOME, its title in the middle of a
/// header bar; a list page's starts with what is chosen and ends with its actions.
fn toolbar(t: &Theme, lead: El, actions: Vec<El>, centred: bool) -> El {
    if t.mac() {
        return row()
            .key("settings-toolbar")
            .w_full()
            .h(t.toolbar_h)
            .pl(if centred { 20.0 } else { 24.0 })
            .pr(14.0)
            .gap(8.0)
            .center_y()
            .fill(t.toolbar)
            .border_sides([0.0, 0.0, 0.5, 0.0], Color::BLACK.alpha(0.6))
            .window_drag()
            .child(row().grow(1.0).min_w(0.0).center_y().child(lead))
            .children(actions);
    }
    let buttons = crate::view::window_buttons(t);
    let mut bar = row()
        .key("settings-toolbar")
        .w_full()
        .h(t.toolbar_h)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .fill(t.toolbar)
        .box_shadow(rune::Shadow { y: 1.0, color: Color::BLACK.alpha(0.3), ..Default::default() })
        .window_drag();
    if centred {
        // Keeps the title centred against the window's buttons.
        if buttons.is_some() {
            bar = bar.child(el().w(crate::view::WINDOW_BUTTONS_W));
        }
        return bar.child(row().grow(1.0).min_w(0.0).justify_center().child(lead)).children(buttons);
    }
    bar.pl(16.0).gap(6.0).child(row().grow(1.0).min_w(0.0).center_y().child(lead)).children(actions).children(buttons)
}

/// The open page, filling the rest of the window. A plain page is a toolbar that names it
/// over a centred column; a list page is its list, then the chosen one under a toolbar of
/// its own. `pane_w` is the pane's width when last laid out.
pub fn pane(s: &App, tab: Tab, t: &Theme, pane_w: Option<f32>) -> El {
    if tab == Tab::Usage {
        return usage::pane(s, t, pane_w);
    }
    let mac = t.mac();
    let l = lay(t, pane_w);
    let page = match tab {
        Tab::Workspaces => Some(workspaces::workspaces(s, t, l)),
        Tab::Connectors => Some(connectors::connectors(s, t, l)),
        Tab::Skills => Some(skills::skills(s, t, l)),
        _ => None,
    };
    let mut c = row().key("settings").grow(1.0).min_w(PANE_MIN_W).h_full().min_h(0.0).fill(t.content);
    let (bar, content) = match page {
        Some(p) => {
            let header = row()
                .key("list-header")
                .w_full()
                .h(t.toolbar_h)
                .pl(14.0)
                .pr(if mac { 10.0 } else { 6.0 })
                .gap(8.0)
                .center_y()
                .fill(t.toolbar)
                .border_sides([0.0, 0.0, 0.5, 0.0], Color::BLACK.alpha(0.6))
                .window_drag()
                .child(text(tab.title()).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).truncate().grow(1.0).min_w(0.0))
                .child(p.head);
            let mut list = col()
                .key("source-list")
                .w(l.list_w)
                .h_full()
                .min_h(0.0)
                .fill(Color::WHITE.alpha(0.03))
                .border_sides([0.0, if mac { 0.5 } else { 1.0 }, 0.0, 0.0], Color::BLACK.alpha(if mac { 0.6 } else { 0.35 }))
                .child(header)
                .child(row().w_full().px(10.0).pt(10.0).pb(if mac { 4.0 } else { 6.0 }).child(p.filter))
                .child(col().key("list-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(p.rows));
            if let Some(n) = p.note {
                list = list.child(row().w_full().px(14.0).py(8.0).child(n));
            }
            if let Some(pin) = p.pinned {
                list = list.child(col().w_full().px(8.0).py(6.0).border_sides([0.5, 0.0, 0.0, 0.0], t.sep).child(pin));
            }
            c = c.child(list);
            (toolbar(t, p.title, p.actions, false), row().w_full().px(if l.two { 24.0 } else { 16.0 }).pt(18.0).pb(24.0).child(p.body))
        }
        None => {
            let body = match tab {
                Tab::Agents => agents::agents(s, t),
                Tab::Devices => devices::devices(s, t),
                Tab::Archived => archived::archived(s, t),
                _ => general::general(s, t),
            };
            let lead = if mac { title_block(t, tab.title(), Some(sub_text(t, "Settings"))) } else { text(tab.title()).key("settings-title").font(TextStyle::new(t.fs, MEDIUM)).color(t.text).truncate() };
            let page = row().w_full().px(if mac { 24.0 } else { 40.0 }).pt(if mac { 20.0 } else { 22.0 }).pb(if mac { 28.0 } else { 32.0 }).justify_center().child(body.w_full().max_w(680.0));
            (toolbar(t, lead, vec![], true), page)
        }
    };
    c = c.child(col().grow(1.0).min_w(0.0).h_full().min_h(0.0).child(bar).child(col().key("settings-body").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(content)));
    if !mac {
        c = c.border_sides([0.0, 0.0, 0.0, 1.0], Color::BLACK.alpha(0.35));
    }
    c
}

pub(super) fn cancel_pairing(s: &mut App) {
    s.pairing = None;
}

/// Pairing a phone, over the whole window: a sheet from the toolbar on macOS, a dialog on
/// GNOME, placed as New Session's is.
pub fn pairing(s: &App, t: &Theme) -> Option<El> {
    if s.settings != Some(Tab::Devices) || s.pairing.is_none() {
        return None;
    }
    Some(if t.mac() {
        scrim("pair-layer", 0.32, cancel_pairing).pt(t.toolbar_h).pb(20.0).items_center().child(devices::pairing_sheet(s, t))
    } else {
        scrim("pair-layer", 0.5, cancel_pairing).padding(30.0).center().child(devices::pairing_sheet(s, t))
    })
}

// ---------------------------------------------------------------------------
// Pieces
// ---------------------------------------------------------------------------

pub(crate) fn section(t: &Theme, title: &str, note: Option<String>, content: El) -> El {
    let mut head = row().w_full().gap(8.0).center_y().child(t.section_title(title)).child(el().grow(1.0));
    if let Some(n) = note {
        head = head.child(t.faint(n));
    }
    col().w_full().gap(if t.mac() { 6.0 } else { 10.0 }).child(head).child(content)
}

/// A form row: a title (and detail under it) at the start, `trailing` at the end.
pub(crate) fn form_row(t: &Theme, title: &str, detail: Option<String>, trailing: El) -> El {
    let mut names = col().grow(1.0).min_w(0.0).gap(1.0).child(t.label(title.to_string()).wrap_anywhere());
    if let Some(d) = detail {
        names = names.child(t.small(d).wrap_anywhere());
    }
    row().w_full().gap(10.0).px(if t.mac() { 12.0 } else { 14.0 }).py(if t.mac() { 8.0 } else { 12.0 }).center_y().child(names).child(trailing)
}

pub(crate) fn footnote(t: &Theme, msg: &str) -> El {
    text(msg.to_string()).font(TextStyle::new(if t.mac() { 11.0 } else { 13.0 }, 400.0).lh(if t.mac() { 16.0 } else { 19.0 })).color(t.text3).wrap_anywhere()
}


pub(crate) fn popup_button(t: &Theme, key: String, label: &str) -> El {
    let mac = t.mac();
    row()
        .key(key)
        .h(if mac { 22.0 } else { 34.0 })
        .pl(if mac { 9.0 } else { 12.0 })
        .pr(if mac { 6.0 } else { 10.0 })
        .gap(8.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(t.control)
        .role("combobox")
        .label(label.to_string())
        .focusable(true)
        .hover(Color::WHITE.alpha(0.06))
        .child(text(label.to_string()).font(TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0)).color(t.text))
        .child(icon(if mac { &ic::UPDOWN } else { &ic::CHEVRON_DOWN }, 10.0).color(t.text2))
}

/// The rows of a list page's list.
pub(super) fn list_rows() -> El {
    col().w_full().px(8.0).pb(8.0).gap(1.0).role("list")
}

/// Whether a name passes what is typed in a list's filter.
pub(super) fn passes(filter: &rune::TextEdit, name: &str) -> bool {
    let q = filter.text.trim().to_lowercase();
    q.is_empty() || name.to_lowercase().contains(&q)
}

/// A part of a list ("Needs you · 1").
pub(super) fn list_heading(t: &Theme, label: String) -> El {
    row().w_full().pl(8.0).pt(10.0).pb(4.0).child(text(label).font(TextStyle::new(if t.mac() { 11.0 } else { 12.0 }, 600.0)).color(t.text3))
}

/// The line a list shows when it has nothing, or nothing that passes its filter.
pub(super) fn list_empty(t: &Theme, filter: &rune::TextEdit, none: &str) -> El {
    row().w_full().px(8.0).py(8.0).child(t.small(if filter.text.trim().is_empty() { none } else { "No matches." }))
}

/// A selectable row of a list page's list: one line, its glyph, its name and a word at the end.
#[allow(clippy::too_many_arguments)]
pub(super) fn list_row(t: &Theme, key: String, selected: bool, h: f32, glyph: El, name: &str, trailing: El, f: impl Fn(&mut App) + 'static) -> El {
    let mac = t.mac();
    let mut r = row()
        .key(key)
        .w_full()
        .h(h)
        .gap(8.0)
        .px(8.0)
        .center_y()
        .radius(t.row_radius)
        .role("listitem")
        .label(name.to_string())
        .focusable(true)
        .on_press(f)
        .child(glyph)
        .child(text(name.to_string()).font(t.font()).color(if selected && mac { Color::WHITE } else { t.text }).truncate().grow(1.0).min_w(0.0))
        .child(trailing);
    r = if selected { r.fill(if mac { t.accent } else { Color::WHITE.alpha(0.1) }) } else { r.hover(Color::WHITE.alpha(0.04)) };
    r
}

/// The word at the end of a list row: a kind, a count, or what it needs.
pub(super) fn trail(t: &Theme, selected: bool, s: impl Into<String>, warn: bool) -> El {
    let on = selected && t.mac();
    text(s.into()).font(TextStyle::new(if t.mac() { 11.0 } else { 12.0 }, 400.0)).color(if on { Color::WHITE.alpha(0.8) } else if warn { t.warn } else { t.text3 })
}

/// A field that narrows a list to what is typed. Escape empties it first.
pub(super) fn filter_field(t: &Theme, key: &str, edit: &rune::TextEdit, placeholder: &str, access: fn(&mut App) -> &mut rune::TextEdit) -> El {
    let mac = t.mac();
    let input = rune::text_input(edit, TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0))
        .single_line()
        .key(format!("{key}-field"))
        .label(placeholder.to_string())
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder(placeholder.to_string(), t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(access)
        .on_input_key(move |s: &mut App, ev: &rune::KeyEvent, _: &mut Tx| {
            if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && !access(s).text.is_empty() {
                access(s).replace_text("");
                return true;
            }
            false
        });
    let mut f = row()
        .key(key.to_string())
        .w_full()
        .h(if mac { 26.0 } else { 34.0 })
        .px(if mac { 8.0 } else { 10.0 })
        .gap(6.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(Color::WHITE.alpha(0.07))
        .child(icon(&ic::SEARCH, if mac { 12.0 } else { 15.0 }).color(t.text3))
        .child(input);
    if !edit.text.is_empty() {
        f = f.child(row().key(format!("{key}-clear")).role("button").label("Clear filter").help("Clear filter").on_press(move |s: &mut App| access(s).replace_text("")).child(icon(&ic::XMARK_CIRCLE, 13.0).color(t.text3)));
    }
    if edit.focused {
        f = f.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }
    f
}

/// A detail in two parts: the long one, and a column of settings beside it, or under it when
/// the detail is narrow.
pub(super) fn two_col(t: &Theme, l: Lay, main: El, side: El) -> El {
    if l.two {
        row().w_full().gap(20.0).items_start().child(main.grow(1.0).min_w(0.0)).child(side.w(if t.mac() { 320.0 } else { 340.0 }))
    } else {
        col().w_full().gap(18.0).child(main.w_full()).child(side.w_full())
    }
}

/// A box of rows with no lines between them (a checklist).
pub(super) fn plain_group(t: &Theme, rows: Vec<El>) -> El {
    let mut b = col().w_full().py(3.0).radius(t.box_radius).fill(t.boxed).clip_rounded(t.box_radius);
    if t.mac() {
        b = b.border(0.5, t.sep);
    }
    b.children(rows)
}

/// A checklist's row: the box, its name, and a note at the end.
pub(super) fn check_row(t: &Theme, check: El, name: String, note: String) -> El {
    let mac = t.mac();
    row().w_full().gap(if mac { 8.0 } else { 10.0 }).px(if mac { 12.0 } else { 14.0 }).py(if mac { 6.0 } else { 10.0 }).center_y().child(check).child(t.label(name).truncate().grow(1.0).min_w(0.0)).child(t.small(note))
}

pub(super) fn ws_name(w: &Workspace) -> &str {
    if w.kind == WorkspaceKind::Scratch {
        "Quick tasks"
    } else {
        &w.name
    }
}


/// The note under settings this connection refuses to change: a paired
/// device gets sessions and approvals, never policy.
pub(super) fn local_only(t: &Theme, what: &str) -> El {
    footnote(t, &format!("{what} can be changed only from the host's own computer, not over a paired connection."))
}
