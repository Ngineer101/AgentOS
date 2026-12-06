//! Settings (⌘,) on macOS, Preferences (Ctrl+,) on GNOME: General (host status), Agents,
//! Workspaces, Connectors, Skills, Devices and Archived.
//!
//! They fill the main window while open: a sidebar of the pages in the session sidebar's
//! place, and the page in the rest (nano page "Desktop settings (full window)"). Workspaces,
//! Connectors and Skills are list pages: their list is a second sidebar, and the chosen one
//! has the rest under a toolbar of its own (nano page "Desktop settings v2"). Not a
//! window of their own: Rune windows each own their state, and Settings edits the same
//! state as the main window (it would need a second copy kept in step).

use crate::look::MEDIUM;
use crate::bridge::{Refresh, Tag};
use crate::icons as ic;
use crate::look::{agent_badge, Btn, Theme};
use crate::model::{login_key, App, Conn, Tab};
use crate::session::pre;
use crate::sheet::{scrim, tilde};
use crate::view::{clip, short_age};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, Icon, ScrollSpec, TextStyle, Tx};
use serde_json::json;

fn tab_icon(tab: Tab) -> &'static Icon {
    match tab {
        Tab::General => &ic::TAB_GENERAL,
        Tab::Agents => &ic::TAB_AGENTS,
        Tab::Workspaces => &ic::TAB_WORKSPACES,
        Tab::Connectors => &ic::TAB_CONNECTORS,
        Tab::Skills => &ic::TAB_SKILLS,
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
    // A host from before skills has no list of them to show.
    for tb in Tab::ALL.into_iter().filter(|tb| *tb != Tab::Skills || s.host_has_skills() || tab == Tab::Skills) {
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
struct ListPage {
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
struct Lay {
    list_w: f32,
    two: bool,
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
fn title_block(t: &Theme, title: &str, sub: Option<El>) -> El {
    col().min_w(0.0).shrink().child(text(title.to_string()).key("settings-title").font(TextStyle::new(t.fs, MEDIUM).lh((t.fs * 1.2).round())).color(t.text).truncate()).children(sub)
}

fn sub_text(t: &Theme, s: impl Into<String>) -> El {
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
    let mac = t.mac();
    let l = lay(t, pane_w);
    let page = match tab {
        Tab::Workspaces => Some(workspaces(s, t, l)),
        Tab::Connectors => Some(connectors(s, t, l)),
        Tab::Skills => Some(skills(s, t, l)),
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
                Tab::Agents => agents(s, t),
                Tab::Devices => devices(s, t),
                Tab::Archived => archived(s, t),
                _ => general(s, t),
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

fn cancel_pairing(s: &mut App) {
    s.pairing = None;
}

/// Pairing a phone, over the whole window: a sheet from the toolbar on macOS, a dialog on
/// GNOME, placed as New Session's is.
pub fn pairing(s: &App, t: &Theme) -> Option<El> {
    if s.settings != Some(Tab::Devices) || s.pairing.is_none() {
        return None;
    }
    Some(if t.mac() {
        scrim("pair-layer", 0.32, cancel_pairing).pt(t.toolbar_h).pb(20.0).items_center().child(pairing_sheet(s, t))
    } else {
        scrim("pair-layer", 0.5, cancel_pairing).padding(30.0).center().child(pairing_sheet(s, t))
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

fn policy_name(p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "Allow",
        ToolPolicy::Ask => "Ask Every Time",
        ToolPolicy::Disabled => "Off",
    }
}
fn policy_short(p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "Allow",
        ToolPolicy::Ask => "Ask",
        ToolPolicy::Disabled => "Off",
    }
}
fn policy_id(p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "auto",
        ToolPolicy::Ask => "ask",
        ToolPolicy::Disabled => "disabled",
    }
}
fn policy_of(id: &str) -> Option<ToolPolicy> {
    Some(match id {
        "auto" => ToolPolicy::Auto,
        "ask" => ToolPolicy::Ask,
        "disabled" => ToolPolicy::Disabled,
        _ => return None,
    })
}
fn next_policy(p: ToolPolicy) -> ToolPolicy {
    match p {
        ToolPolicy::Auto => ToolPolicy::Ask,
        ToolPolicy::Ask => ToolPolicy::Disabled,
        ToolPolicy::Disabled => ToolPolicy::Auto,
    }
}

/// Set a connector's policy: `which` is `read`, `write`, or a tool's name (`None` clears its
/// override).
fn set_policy(s: &mut App, cid: &str, which: &str, p: Option<ToolPolicy>) {
    let params = match which {
        "read" => json!({"connector_id": cid, "read_policy": p}),
        "write" => json!({"connector_id": cid, "write_policy": p}),
        tool => json!({"connector_id": cid, "tool_policies": {tool: p}}),
    };
    s.act("Set tool policy", m::CONNECTOR_UPDATE, params, Refresh::Connectors);
}

/// A pop-up picker for a policy: the native menu on macOS, else each press steps to the next.
fn pick_policy(s: &mut App, tx: &mut Tx, key: String, cid: String, which: String, current: ToolPolicy, can_reset: bool) {
    if rune::popup_menu_supported() {
        let mut menu = rune::PopupMenu::new();
        for p in [ToolPolicy::Auto, ToolPolicy::Ask, ToolPolicy::Disabled] {
            menu = menu.item(rune::PopupItem::new(policy_id(p), policy_name(p)).checked(p == current));
        }
        if can_reset {
            menu = menu.separator().item(rune::PopupItem::new("default", "Use the Default"));
        }
        tx.popup_menu(menu, key, move |s: &mut App, picked, _| match picked {
            Some("default") => set_policy(s, &cid, &which, None),
            Some(id) => set_policy(s, &cid, &which, policy_of(id)),
            None => {}
        });
    } else {
        set_policy(s, &cid, &which, Some(next_policy(current)));
    }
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
fn list_rows() -> El {
    col().w_full().px(8.0).pb(8.0).gap(1.0).role("list")
}

/// Whether a name passes what is typed in a list's filter.
fn passes(filter: &rune::TextEdit, name: &str) -> bool {
    let q = filter.text.trim().to_lowercase();
    q.is_empty() || name.to_lowercase().contains(&q)
}

/// A part of a list ("Needs you · 1").
fn list_heading(t: &Theme, label: String) -> El {
    row().w_full().pl(8.0).pt(10.0).pb(4.0).child(text(label).font(TextStyle::new(if t.mac() { 11.0 } else { 12.0 }, 600.0)).color(t.text3))
}

/// The line a list shows when it has nothing, or nothing that passes its filter.
fn list_empty(t: &Theme, filter: &rune::TextEdit, none: &str) -> El {
    row().w_full().px(8.0).py(8.0).child(t.small(if filter.text.trim().is_empty() { none } else { "No matches." }))
}

/// A selectable row of a list page's list: one line, its glyph, its name and a word at the end.
#[allow(clippy::too_many_arguments)]
fn list_row(t: &Theme, key: String, selected: bool, h: f32, glyph: El, name: &str, trailing: El, f: impl Fn(&mut App) + 'static) -> El {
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
fn trail(t: &Theme, selected: bool, s: impl Into<String>, warn: bool) -> El {
    let on = selected && t.mac();
    text(s.into()).font(TextStyle::new(if t.mac() { 11.0 } else { 12.0 }, 400.0)).color(if on { Color::WHITE.alpha(0.8) } else if warn { t.warn } else { t.text3 })
}

/// A field that narrows a list to what is typed. Escape empties it first.
fn filter_field(t: &Theme, key: &str, edit: &rune::TextEdit, placeholder: &str, access: fn(&mut App) -> &mut rune::TextEdit) -> El {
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
fn two_col(t: &Theme, l: Lay, main: El, side: El) -> El {
    if l.two {
        row().w_full().gap(20.0).items_start().child(main.grow(1.0).min_w(0.0)).child(side.w(if t.mac() { 320.0 } else { 340.0 }))
    } else {
        col().w_full().gap(18.0).child(main.w_full()).child(side.w_full())
    }
}

/// A box of rows with no lines between them (a checklist).
fn plain_group(t: &Theme, rows: Vec<El>) -> El {
    let mut b = col().w_full().py(3.0).radius(t.box_radius).fill(t.boxed).clip_rounded(t.box_radius);
    if t.mac() {
        b = b.border(0.5, t.sep);
    }
    b.children(rows)
}

/// A checklist's row: the box, its name, and a note at the end.
fn check_row(t: &Theme, check: El, name: String, note: String) -> El {
    let mac = t.mac();
    row().w_full().gap(if mac { 8.0 } else { 10.0 }).px(if mac { 12.0 } else { 14.0 }).py(if mac { 6.0 } else { 10.0 }).center_y().child(check).child(t.label(name).truncate().grow(1.0).min_w(0.0)).child(t.small(note))
}

fn ws_name(w: &Workspace) -> &str {
    if w.kind == WorkspaceKind::Scratch {
        "Quick tasks"
    } else {
        &w.name
    }
}

// ---------------------------------------------------------------------------
// General: connection, host status
// ---------------------------------------------------------------------------

/// The note under settings this connection refuses to change: a paired
/// device gets sessions and approvals, never policy.
fn local_only(t: &Theme, what: &str) -> El {
    footnote(t, &format!("{what} can be changed only from the host's own computer, not over a paired connection."))
}

fn general(s: &App, t: &Theme) -> El {
    let mut c = col().key("general").w_full().gap(18.0);
    c = c.child(connection(s, t));
    let Some(info) = &s.info else {
        return c.child(t.small("Waiting for the host…"));
    };
    let rerun = if s.admin {
        t.icon_act(&ic::REFRESH, "Run the checks again", |s| s.call(Tag::HostInfo, m::HOST_CHECK, json!({})))
    } else {
        t.button_dimmed("Re-run Checks", Btn::Default, None)
    };
    c = c.child(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(el().w(44.0).h(44.0).pixels(crate::brand::logo()))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(text("AgentOS").font(TextStyle::new(15.0, MEDIUM)).color(t.text))
                    .help(format!("Host {} · version {} · {} · protocol {}", info.host_id, info.version, info.os, info.protocol_version)),
            )
            .child(rerun.key("rerun")),
    );
    let ok = |b: bool, yes: &str, no: &str| t.status(if b { t.ok } else { t.warn }, if b { yes } else { no }, !b);
    let sb = &info.sandbox;
    let mut rows = vec![
        form_row(t, "Sandbox", Some(format!("{} keeps each agent inside its workspace and network rules", sb.backend)), ok(sb.ok, "Working", "Needs attention")),
        form_row(t, "sandbox-runtime", None, t.small(sb.runtime_version.clone().unwrap_or_else(|| "Not installed".into()))),
    ];
    for p in &sb.prerequisites {
        let trailing = if p.present { icon(&ic::CHECK, 14.0).color(t.ok) } else { t.mono(p.install.clone().unwrap_or_else(|| "missing".into())) };
        rows.push(form_row(t, &p.name, None, trailing));
    }
    if let Some(pr) = &sb.problem {
        rows.push(form_row(t, "Problem", Some(pr.clone()), el()));
    }
    c = c.child(section(t, "Sandbox", Some("What keeps agents in their workspace".into()), t.group(rows, if t.mac() { 12.0 } else { 0.0 })));
    c = c.child(section(t, if t.mac() { "Voice input" } else { "Voice Input" }, None, voice_box(s, t)));
    let liquid = s.liquid;
    let look = vec![form_row(
        t,
        if t.mac() { "Liquid background" } else { "Liquid Background" },
        Some("Slow liquid metal, faintly, behind sessions and Home. It rests while the window is behind another or you are away.".into()),
        t.switch(liquid, "Liquid background", move |s: &mut App| s.set_liquid(!liquid)).key("liquid-switch"),
    )];
    c = c.child(section(t, "Appearance", Some("On this computer".into()), t.group(look, if t.mac() { 12.0 } else { 0.0 })));
    let r = &info.relay;
    let relay = vec![
        form_row(
            t,
            "Status",
            r.error.clone(),
            if !r.configured {
                t.small("Off")
            } else {
                t.status(if r.connected { t.ok } else { t.warn }, if r.connected { "Connected" } else { "Disconnected" }, !r.connected)
            },
        ),
        form_row(t, "Address", None, t.mono(r.url.clone().unwrap_or_else(|| "Not configured: start the host with --relay-url to pair phones".into())).font(TextStyle::new(t.fs_mono, 400.0).mono()).color(t.text2)),
    ];
    let relay_note = if s.link_remote {
        "This app is paired with the host through it"
    } else {
        "How your phone reaches this computer"
    };
    c.child(section(t, "Relay", Some(relay_note.into()), t.group(relay, if t.mac() { 12.0 } else { 0.0 })))
}

/// How this app reaches its host: the local one, or a paired remote host
/// through the relay. This is where a laptop pairs with the machine that
/// runs the agents.
fn connection(s: &App, t: &Theme) -> El {
    let here = if cfg!(target_os = "macos") && t.mac() { "this Mac" } else { "this computer" };
    let now = if s.link_remote {
        format!("Remote host {}", s.remote_host.clone().unwrap_or_default())
    } else if s.conn == Conn::Connected {
        here.to_string()
    } else {
        "Not connected".to_string()
    };
    let mut rows = vec![form_row(
        t,
        "Connection",
        if s.link_remote { Some("Sessions and approvals from here; the host keeps its settings to its own computer".to_string()) } else { None },
        t.label(now),
    )];
    if s.link_remote {
        rows.push(form_row(
            t,
            "Paired host",
            Some(format!("Switch back to the host on {here}")),
            t.small_button(&format!("Use {here}"), |s| s.use_local_host()).key("use-local"),
        ));
    } else if let Some(name) = s.remote_host.clone() {
        rows.push(form_row(
            t,
            "Paired host",
            Some("Reached through the relay, end to end".into()),
            t.small_button(&format!("Connect to {name}"), move |s| s.connect_remote()).key("connect-remote"),
        ));
    }
    let mut c = col().w_full().gap(if t.mac() { 6.0 } else { 10.0 })
        .child(section(
            t,
            "Connection",
            Some(format!("The host this app talks to: {here}'s own, or a paired one")),
            t.group(rows, if t.mac() { 12.0 } else { 0.0 }),
        ));
    if let Some(p) = &s.pair_remote {
        c = c.child(pair_remote_form(p, t));
    } else {
        c = c.child(
            row().w_full().child(el().grow(1.0))
                .child(t.small_button("Pair with a Remote Host…", |s| s.start_remote_pair()).key("pair-remote")),
        );
    }
    c
}

/// The form that pairs this app with a remote host: paste the code its
/// `agenthost device pair` shows, name this app, and wait for the host to
/// accept. While it waits, the 6-digit code to compare appears.
fn pair_remote_form(p: &crate::model::PairRemote, t: &Theme) -> El {
    let mut rows = vec![];
    if p.busy {
        if let Some(code) = &p.code {
            rows.push(form_row(
                t,
                "Compare the code",
                Some("The host shows the same code. Confirm there, and pairing finishes.".into()),
                text(code.clone()).font(TextStyle::new(if t.mac() { 17.0 } else { 20.0 }, MEDIUM)).color(t.text).selectable(true),
            ));
        } else {
            rows.push(form_row(t, "Reaching the relay", Some("The host's pairing slot is single-use and expires in two minutes.".into()), t.small("…")));
        }
    } else {
        rows.push(form_row(
            t,
            "Pairing code",
            Some("On the host, run `agenthost device pair`, then paste here what it shows (agenthost://pair?…).".into()),
            row().w(360.0).child(t.field_submit(&p.payload, "agenthost://pair?…", |s| &mut s.pair_remote.as_mut().unwrap().payload, |s, _| s.send_remote_pair())),
        ));
        rows.push(form_row(
            t,
            "This app's name",
            Some("What the host's device list shows for this app.".into()),
            row()
                .w(360.0)
                .gap(6.0)
                .center_y()
                .child(t.field(&p.name, "Desktop on laptop", |s| &mut s.pair_remote.as_mut().unwrap().name))
                .child(t.small_button("Pair", |s| s.send_remote_pair()).key("pair-send"))
                .child(t.small_button("Cancel", |s| s.cancel_remote_pair()).key("pair-cancel")),
        ));
    }
    if let Some(e) = &p.error {
        rows.push(form_row(t, "Pairing failed", Some(e.clone()), el()));
    }
    let mut c = col().w_full().gap(if t.mac() { 6.0 } else { 10.0 }).child(t.group(rows, if t.mac() { 12.0 } else { 0.0 }));
    if p.busy {
        c = c.child(row().w_full().pt(2.0).child(el().grow(1.0)).child(t.small_button("Close", |s| s.cancel_remote_pair()).key("pair-close")));
    }
    c
}

fn voice_box(s: &App, t: &Theme) -> El {
    let Some(v) = &s.voice else {
        return t.group(vec![form_row(t, "Speech model", Some("This host has no voice input. Update agenthostd.".into()), el())], 0.0);
    };
    let detail = format!("{} · on this computer · {} MB", v.model, v.download_bytes / 1_000_000);
    // A host that had only the live model fetches the second one while voice input already works.
    let trailing = if let Some(p) = &v.progress {
        t.small(format!("Downloading… {}%", p.received * 100 / p.total.max(1)))
    } else if v.ready {
        text("Installed").font(TextStyle::new(if t.mac() { 12.0 } else { 13.0 }, 400.0)).color(t.ok)
    } else {
        t.icon_act(&ic::DOWNLOAD, "Download the speech model", |s| s.download_voice())
    };
    let mut rows = vec![form_row(t, "Speech model", Some(detail), trailing)];
    if let (Some(e), None) = (&v.error, &v.progress) {
        rows.push(form_row(t, "Last error", Some(e.clone()), el()));
    }
    t.group(rows, if t.mac() { 12.0 } else { 0.0 })
}

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

fn login_detail(a: &AgentStatus) -> String {
    let mut parts = vec![if a.profile_name.is_some() { "Profile".to_string() } else { "Default login".to_string() }];
    if let Some(d) = &a.config_dir {
        parts.push(tilde(d));
    }
    if a.profile_name.is_none() {
        if let Some(v) = &a.version {
            parts.push(v.clone());
        }
    }
    parts.join(" · ")
}

fn sessions_of(s: &App, key: &str) -> (usize, usize) {
    let mine: Vec<&Session> = s.sessions.iter().filter(|x| x.profile_id.clone().unwrap_or_else(|| x.agent.as_str().to_string()) == key).collect();
    (mine.iter().filter(|x| !x.state.is_terminal()).count(), mine.len())
}

fn agents(s: &App, t: &Theme) -> El {
    let Some(info) = &s.info else { return col().w_full().child(t.small("Waiting for the host…")) };
    if !t.mac() {
        return gnome_agents(s, info, t);
    }
    let selected = s.sel_agent.clone().or_else(|| info.agents.iter().find(|a| a.profile_id.is_some() && a.profile_name.is_some()).map(login_key));
    let mut rows = vec![];
    for a in &info.agents {
        let key = login_key(a);
        let on = selected.as_deref() == Some(key.as_str());
        let status = if a.available {
            t.status(t.ok, "Ready", false)
        } else {
            t.status(t.warn, &a.problem.clone().map(|p| capitalize(&p)).unwrap_or_else(|| "Unavailable".into()), true)
        };
        let k2 = key.clone();
        let mut r = row()
            .key(format!("agent-{key}"))
            .w_full()
            .gap(10.0)
            .px(12.0)
            .py(10.0)
            .center_y()
            .role("listitem")
            .label(a.label())
            .focusable(true)
            .on_press(move |s: &mut App| s.sel_agent = Some(k2.clone()))
            .child(agent_badge(t, a.agent, 26.0, true))
            .child(col().grow(1.0).min_w(0.0).child(t.label(a.label())).child(t.small(login_detail(a))))
            .child(status);
        if on {
            r = r.fill(t.accent.alpha(0.22));
        }
        rows.push(r);
    }
    let sel = info.agents.iter().find(|a| Some(login_key(a)) == selected);
    let removable = sel.and_then(|a| a.profile_name.as_ref().and(a.profile_id.clone()));
    let remove: Option<Box<dyn Fn(&mut App)>> = if s.admin {
        removable.map(|id| {
            Box::new(move |s: &mut App| {
                s.act("Remove profile", m::AGENT_PROFILE_REMOVE, json!({"profile_id": id}), Refresh::HostInfo);
                s.sel_agent = None;
            }) as Box<dyn Fn(&mut App)>
        })
    } else {
        None
    };
    let list = if s.admin {
        t.group(rows, 48.0).child(t.plus_minus(
            "Add a Login",
            |s: &mut App, _: &mut Tx| {
                s.adding_profile = true;
                s.profile_name.focused = true;
            },
            remove,
            "+ adds another login (a profile) of an agent",
        ))
    } else {
        t.group(rows, 48.0)
    };
    let mut c = col().key("agents").w_full().gap(18.0).child(section(t, "Agent logins", Some("Each login can be picked per session".into()), list));
    if !s.admin {
        c = c.child(local_only(t, "Logins"));
    }
    if let Some(p) = sign_in_panel(s, info, t) {
        c = c.child(p);
    }
    if s.adding_profile {
        c = c.child(profile_form(s, info, t));
    } else if let Some(a) = sel {
        c = c.child(agent_detail(s, a, t));
    }
    if let Some(g) = model_gateways(s, t) {
        c = c.child(g);
    }
    c
}

/// Model gateways: one row per kind the host knows, with its key set,
/// replaced or removed here (admin only). `None` for a host without them.
fn model_gateways(s: &App, t: &Theme) -> Option<El> {
    if !s.host_has_model_gateways() {
        return None;
    }
    let field_w = if t.mac() { 260.0 } else { 300.0 };
    let mut rows = vec![];
    for kind in ModelGatewayKind::ALL {
        let set = s.model_gateways.iter().find(|g| g.kind == kind);
        let agents = kind.agents().iter().map(|a| a.display_name()).collect::<Vec<_>>().join(", ");
        let detail = match set {
            Some(g) => format!("Key {} · models for {agents}", g.key_hint),
            None => format!("Not set up · would serve {agents}"),
        };
        let editing = s.gateway_editing == Some(kind);
        let trailing = if !s.admin {
            el()
        } else if editing {
            row()
                .w(field_w)
                .gap(6.0)
                .center_y()
                .child(row().grow(1.0).min_w(0.0).child(t.field_submit(&s.gateway_key, "API key", |s| &mut s.gateway_key, |s: &mut App, _: &mut Tx| s.save_gateway_key()).key(format!("gateway-key-{}", kind.as_str()))))
                .child(t.small_button("Save", |s| s.save_gateway_key()).key(format!("gateway-save-{}", kind.as_str())))
                .child(t.small_button("Cancel", |s| s.edit_gateway_key(None)))
        } else {
            let page = kind.key_page();
            let mut r = row().gap(8.0).center_y();
            if set.is_none() {
                r = r.child(t.icon_action(&ic::EXTERNAL, "Get a key: open the gateway's page", move |s, tx| {
                    if tx.open_url(page).is_err() {
                        s.error = Some(format!("Could not open the browser. The key page is {page}"));
                    }
                }));
            }
            r = r.child(
                t.icon_act(&ic::KEY, if set.is_some() { "Replace Key" } else { "Add Key" }, move |s| s.edit_gateway_key(Some(kind)))
                    .key(format!("gateway-edit-{}", kind.as_str())),
            );
            if set.is_some() {
                r = r.child(
                    t.icon_act_danger(&ic::TRASH, "Remove the key", move |s| s.act("Remove the gateway", m::MODEL_GATEWAY_REMOVE, json!({"kind": kind}), Refresh::ModelGateways))
                        .key(format!("gateway-remove-{}", kind.as_str())),
                );
            }
            r
        };
        rows.push(form_row(t, kind.display_name(), Some(detail), trailing).key(format!("gateway-{}", kind.as_str())));
    }
    let note = "The key stays on the host's computer. Sessions reach the gateway through the host, which adds the key on the way out, so agents never see it. Pick a gateway model from a session's model menu.";
    let mut c = col()
        .key("model-gateways")
        .w_full()
        .gap(6.0)
        .child(section(t, "Model Gateways", Some("Open models through one key".into()), t.group(rows, if t.mac() { 12.0 } else { 0.0 })))
        .child(footnote(t, note));
    if !s.admin {
        c = c.child(local_only(t, "Gateways"));
    }
    Some(c)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn agent_detail(s: &App, a: &AgentStatus, t: &Theme) -> El {
    let key = login_key(a);
    let (live, total) = sessions_of(s, &key);
    let env = a.agent.profile_env().unwrap_or("its config folder setting");
    let mut rows = vec![];
    if let Some(n) = &a.profile_name {
        rows.push(form_row(t, "Name", None, t.label(n.clone())));
    }
    if let Some(d) = &a.config_dir {
        let dir = d.clone();
        // Over a paired connection the folder is on another computer; opening
        // it here would show the wrong thing, or nothing.
        let trailing = if s.admin {
            let btn = t.icon_act(&ic::FOLDER, if t.mac() { "Show in Finder" } else { "Open Folder" }, move |s| s.reveal(&dir));
            row().gap(10.0).center_y().child(t.mono(tilde(d)).color(t.text2)).child(btn)
        } else {
            row().child(t.mono(tilde(d)).color(t.text2))
        };
        rows.push(form_row(t, "Config folder", Some(format!("What {env} points at")), trailing));
    }
    let login_state = if a.available { "Logged in".to_string() } else { capitalize(a.problem.as_deref().unwrap_or("not logged in")) };
    let fix = a.fix.clone();
    let login_btn = match fix {
        Some(f) if !a.available => t.icon_action(&ic::COPY, "Copy Login Command", move |s, tx| {
            tx.copy(f.clone());
            s.notice = Some(format!("Copied. Run it in a terminal: {f}"));
        }),
        _ => el(),
    };
    let login_btn = match sign_in_button(s, a, t) {
        Some(b) => row().gap(8.0).center_y().child(login_btn).child(b),
        None => login_btn,
    };
    rows.push(form_row(t, "Login", Some(login_state), login_btn));
    rows.push(form_row(t, "Sessions", None, t.small(format!("{live} live · {total} total")).font(TextStyle::new(t.fs, 400.0))));
    let note = if a.profile_name.is_some() {
        "Sessions on this login can write only to its folder, and no other session can read it. Removing the profile keeps the folder."
    } else {
        "The agent's own login. Add a profile with + to use a second subscription (work and personal, say)."
    };
    col().w_full().gap(6.0).child(t.section_title(&a.label())).child(t.group(rows, 12.0)).child(footnote(t, note))
}

/// "Sign In" for a login the host can sign in from the app. Shown for a
/// login that reads as logged in too ("Sign In Again"): one that ran out
/// still does, until a session finds out.
fn sign_in_button(s: &App, a: &AgentStatus, t: &Theme) -> Option<El> {
    if !a.sign_in {
        return None;
    }
    let (agent, id) = (a.agent, login_key(a));
    let busy = s.agent_login.as_ref().is_some_and(|l| l.agent == agent && l.profile_id == id);
    let title = if a.logged_in { "Sign In Again" } else { "Sign In" };
    let b = t.small_button(title, move |s| s.start_agent_login(agent, id.clone())).key(format!("sign-in-{}", login_key(a)));
    Some(if busy { b.disabled(true).opacity(0.55) } else { b })
}

/// The sign-in that is waiting: where to finish it, and a place for the
/// code its page may end with.
fn sign_in_panel(s: &App, info: &HostInfo, t: &Theme) -> Option<El> {
    let l = s.agent_login.as_ref()?;
    let name = info
        .agents
        .iter()
        .find(|a| a.agent == l.agent && login_key(a) == l.profile_id)
        .map(|a| a.label())
        .unwrap_or_else(|| l.agent.display_name().to_string());
    let checking = l.state == AgentLoginState::Checking;
    // At the computer the host's login command opened the page itself; over
    // a paired connection it could not, so the link is the way in.
    let key = l.answer == AgentLoginAnswer::ApiKey;
    let how = if key {
        "Open the dashboard, create an API key, and paste it here."
    } else if s.admin {
        "The sign-in page opened in this computer's browser. Sign in there. If the page ends with a code instead of finishing by itself, paste the code here."
    } else {
        "Open the sign-in page, sign in, then paste the code the page ends with."
    };
    let (page_label, open_help, copy_help) = if key {
        ("Dashboard", "Open the dashboard", "Copy the dashboard link")
    } else {
        ("Sign-in page", "Open the sign-in page", "Copy the sign-in link")
    };
    let mut links = row().gap(8.0).center_y();
    if let Some(url) = l.url.clone() {
        let u = url.clone();
        links = links
            .child(t.icon_action(&ic::EXTERNAL, open_help, move |s, tx| {
                if tx.open_url(&u).is_err() {
                    s.error = Some("Could not open the browser. Copy the link instead.".into());
                }
            }))
            .child(t.icon_action(&ic::LINK, copy_help, move |s, tx| {
                tx.copy(url.clone());
                s.notice = Some("Copied the link.".into());
            }));
    }
    let mut rows = vec![form_row(t, page_label, Some(how.into()), links)];
    if l.wants_code {
        let field_w = if t.mac() { 300.0 } else { 340.0 };
        let trailing = if checking {
            row().child(t.small(if key { "Saving the key…" } else { "Checking the code…" }))
        } else {
            row()
                .w(field_w)
                .gap(6.0)
                .center_y()
                .child(row().grow(1.0).min_w(0.0).child(t.field_submit(&s.login_code, if key { "API key" } else { "Code from the page" }, |s| &mut s.login_code, |s: &mut App, _: &mut Tx| s.send_login_code()).key("login-code")))
                .child(t.small_button("Submit", |s| s.send_login_code()).key("login-code-submit"))
        };
        rows.push(form_row(t, if key { "API key" } else { "Code" }, None, trailing));
    }
    Some(
        col()
            .key("sign-in-panel")
            .w_full()
            .gap(6.0)
            .child(t.section_title(format!("Signing in to {name}")))
            .child(t.group(rows, 12.0))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .pt(6.0)
                    .child(footnote(t, if key { "The host runs the agent's own login command and waits up to ten minutes. The key is handed to it, kept where the agent keeps its login, and never logged." } else { "The host runs the agent's own login command and waits up to ten minutes. The code is handed to it and not kept." }).shrink())
                    .child(el().grow(1.0))
                    .child(t.button("Cancel", Btn::Default, None, |s| s.cancel_agent_login()).key("sign-in-cancel")),
            ),
    )
}

/// "Add a login": another login of an agent, kept in its own config folder.
fn profile_form(s: &App, info: &HostInfo, t: &Theme) -> El {
    let mut kinds: Vec<AgentKind> = vec![];
    for a in &info.agents {
        if a.agent.profile_env().is_some() && !kinds.contains(&a.agent) {
            kinds.push(a.agent);
        }
    }
    let mut pick = row().gap(6.0).flex_wrap();
    for kind in kinds {
        let on = s.profile_agent == Some(kind);
        pick = pick.child(t.button(kind.display_name(), if on { Btn::Primary } else { Btn::Default }, None, move |s| s.profile_agent = Some(kind)).key(format!("kind-{}", kind.as_str())));
    }
    let setting = s
        .profile_agent
        .and_then(|a| a.profile_env())
        .map(|v| format!("The folder the agent's {v} setting points at, e.g. ~/.claude-work. Log in there once (the command shows after adding)."))
        .unwrap_or_else(|| "Pick the agent, then give the login a name and its config folder.".into());
    let choose = t.small_button_tx("Choose…", |_, tx| {
        let options = rune::FileDialogOptions { title: "The agent's config folder".into(), ..Default::default() };
        tx.open_folder(options, |s: &mut App, result, _| match result {
            Ok(Some(p)) => s.profile_dir.replace_text(&p.display().to_string()),
            Ok(None) => {}
            Err(e) => s.error = Some(format!("Could not open the folder picker: {e}")),
        });
    });
    let field_w = if t.mac() { 300.0 } else { 340.0 };
    let rows = vec![
        form_row(t, "Agent", None, pick),
        form_row(t, "Name", None, row().w(field_w).child(t.field(&s.profile_name, "Work", |s| &mut s.profile_name))),
        form_row(t, "Config folder", Some(setting), row().w(field_w).gap(6.0).center_y().child(row().grow(1.0).min_w(0.0).child(t.field_submit(&s.profile_dir, "~/.claude-work", |s| &mut s.profile_dir, |s: &mut App, _: &mut Tx| s.add_profile()))).child(choose)),
    ];
    col()
        .key("profile-form")
        .w_full()
        .gap(6.0)
        .child(t.section_title("New login"))
        .child(t.group(rows, 12.0))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .pt(6.0)
                .child(footnote(t, "Each login is its own subscription. New sessions can pick it; its folder stays hidden from every other session.").shrink())
                .child(el().grow(1.0))
                .child(t.button("Cancel", Btn::Default, None, |s| s.adding_profile = false))
                .child(t.button("Add Login", Btn::Primary, None, |s| s.add_profile()).key("add-profile")),
        )
}

fn gnome_agents(s: &App, info: &HostInfo, t: &Theme) -> El {
    let mut rows = vec![];
    for a in &info.agents {
        let key = login_key(a);
        let profile = a.profile_name.is_some();
        let open = profile && s.sel_agent.as_deref() == Some(key.as_str());
        let k2 = key.clone();
        let mut r = row()
            .key(format!("agent-{key}"))
            .w_full()
            .gap(12.0)
            .px(14.0)
            .py(12.0)
            .center_y()
            .child(agent_badge(t, a.agent, 32.0, true))
            .child(col().grow(1.0).min_w(0.0).child(t.label(a.label())).child(t.small(if a.available { login_detail(a) } else { capitalize(a.problem.as_deref().unwrap_or("not logged in")) })));
        if a.available {
            r = r.child(text("Ready").font(TextStyle::new(13.0, 400.0)).color(t.ok));
            if let Some(b) = sign_in_button(s, a, t) {
                r = r.child(b);
            }
        } else if let Some(b) = sign_in_button(s, a, t) {
            r = r.child(b);
        } else if let Some(f) = a.fix.clone() {
            r = r.child(t.button_tx("How to Log In", Btn::Default, None, move |s, tx| {
                tx.copy(f.clone());
                s.notice = Some(format!("Copied. Run it in a terminal: {f}"));
            }));
        }
        if profile {
            r = r
                .role("button")
                .expanded(open)
                .focusable(true)
                .on_press(move |s: &mut App| s.sel_agent = if s.sel_agent.as_deref() == Some(k2.as_str()) { None } else { Some(k2.clone()) })
                .child(icon(if open { &ic::CHEVRON_UP } else { &ic::CHEVRON_DOWN }, 14.0).color(t.text));
        }
        let mut block = col().w_full().child(r);
        if open {
            let (live, _) = sessions_of(s, &key);
            let env = a.agent.profile_env().unwrap_or("");
            let sub = |title: &str, detail: El, trailing: El| {
                row()
                    .w_full()
                    .pl(58.0)
                    .pr(14.0)
                    .py(10.0)
                    .gap(10.0)
                    .center_y()
                    .border_sides([1.0, 0.0, 0.0, 0.0], Color::BLACK.alpha(0.25))
                    .child(col().grow(1.0).min_w(0.0).gap(2.0).child(t.label(title.to_string())).child(detail))
                    .child(trailing)
            };
            if let Some(n) = &a.profile_name {
                block = block.child(
                    row()
                        .w_full()
                        .pl(58.0)
                        .pr(14.0)
                        .py(10.0)
                        .border_sides([1.0, 0.0, 0.0, 0.0], Color::BLACK.alpha(0.25))
                        .child(col().gap(2.0).child(t.small("Name")).child(t.label(n.clone()))),
                );
            }
            if let Some(d) = &a.config_dir {
                let trailing = if s.admin {
                    let dir = d.clone();
                    row().size(34.0, 34.0).center().radius(t.btn_radius).role("button").label("Open the folder").hover(Color::WHITE.alpha(0.08)).on_press(move |s: &mut App| s.reveal(&dir)).child(icon(&ic::FOLDER, 16.0).color(t.text))
                } else {
                    el()
                };
                block = block.child(sub(
                    "Config Folder",
                    t.mono_small(format!("{} · {env}", tilde(d))),
                    trailing,
                ));
            }
            let login = if a.available { format!("Logged in · {live} live session{}", if live == 1 { "" } else { "s" }) } else { capitalize(a.problem.as_deref().unwrap_or("")) };
            let copy = match a.fix.clone() {
                Some(f) => t.icon_action(&ic::COPY, "Copy Login Command", move |s, tx| {
                    tx.copy(f.clone());
                    s.notice = Some(format!("Copied: {f}"));
                }),
                None => el(),
            };
            block = block.child(sub("Login", t.small(login), copy));
            if let Some(id) = a.profile_id.clone().filter(|_| s.admin) {
                block = block.child(
                    row().w_full().pl(58.0).py(10.0).border_sides([1.0, 0.0, 0.0, 0.0], Color::BLACK.alpha(0.25)).child(t.icon_act_danger(&ic::TRASH, "Remove Profile…", move |s| {
                        s.act("Remove profile", m::AGENT_PROFILE_REMOVE, json!({"profile_id": id}), Refresh::HostInfo);
                        s.sel_agent = None;
                    })),
                );
            }
            block = block.fill(Color::WHITE.alpha(0.02));
        }
        rows.push(block);
    }
    let add = row()
        .h(34.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(t.control)
        .role("button")
        .label("Add Profile")
        .hover(Color::WHITE.alpha(0.06))
        .child(icon(&ic::PLUS, 13.0).color(t.text))
        .child(text("Add Profile").font(TextStyle::new(14.5, MEDIUM)).color(t.text));    let add = if s.admin {
        add.on_press(|s: &mut App| s.adding_profile = true)
    } else {
        add.disabled(true).opacity(0.55)
    };
    let head = row()
        .w_full()
        .center_y()
        .child(col().grow(1.0).gap(2.0).child(t.section_title("Agent Logins")).child(t.small("Each login can be picked when you start a session").font(TextStyle::new(14.0, 400.0))))
        .child(add);
    let mut c = col().key("agents").w_full().gap(24.0).child(col().w_full().gap(12.0).child(head).child(t.group(rows, 0.0)));
    if let Some(p) = sign_in_panel(s, info, t) {
        c = c.child(p);
    }
    if !s.admin {
        c = c.child(local_only(t, "Logins"));
    }
    if s.adding_profile {
        c = c.child(profile_form(s, info, t));
    }
    if let Some(g) = model_gateways(s, t) {
        c = c.child(g);
    }
    c.child(col().w_full().gap(12.0).child(t.section_title("Voice Input")).child(voice_box(s, t)))
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

pub(crate) fn pick_workspace_folder(tx: &mut Tx) {
    let options = rune::FileDialogOptions { title: "Add a folder agents may work in".into(), ..Default::default() };
    tx.open_folder(options, |s: &mut App, result, _| match result {
        Ok(Some(p)) => s.add_workspace_path(&p.display().to_string(), false),
        Ok(None) => {}
        Err(_) => {
            // No picker here (no portal, headless): type the path in Settings › Workspaces.
            if s.settings != Some(Tab::Workspaces) {
                s.open_settings(Tab::Workspaces);
            }
            s.adding_workspace = true;
            s.ws_path.focused = true;
        }
    });
}

fn workspaces(s: &App, t: &Theme, l: Lay) -> ListPage {
    let mac = t.mac();
    let mut ws: Vec<&Workspace> = s.workspaces.iter().collect();
    ws.sort_by_key(|w| w.kind != WorkspaceKind::Scratch);
    let selected = s.sel_ws.clone().filter(|id| s.workspace(id).is_some()).or_else(|| ws.iter().find(|w| w.kind != WorkspaceKind::Scratch).or(ws.first()).map(|w| w.workspace_id.clone()));
    let h = if mac { 30.0 } else { 38.0 };
    let mut rows = list_rows();
    let mut any = false;
    for w in ws.iter().filter(|w| passes(&s.ws_filter, ws_name(w))) {
        any = true;
        let on = !s.ws_roots && selected.as_deref() == Some(w.workspace_id.as_str());
        let quick = w.kind == WorkspaceKind::Scratch;
        let glyph = if quick { icon(&ic::BOLT, 14.0).color(if on && mac { Color::WHITE } else { t.bolt }) } else { icon(&ic::FOLDER, 15.0).color(if on && mac { Color::WHITE } else { rune::color::hex("#5fb0ff").unwrap_or(t.accent) }) };
        let kind = match w.kind {
            WorkspaceKind::Scratch => "Built in",
            WorkspaceKind::Repo => "Git repo",
            WorkspaceKind::Folder => "Folder",
        };
        let id = w.workspace_id.clone();
        rows = rows.child(list_row(t, format!("ws-{}", w.workspace_id), on, h, row().w(16.0).center().child(glyph), ws_name(w), trail(t, on, kind, false), move |s| {
            if s.sel_ws.as_deref() != Some(id.as_str()) {
                s.host_filter.clear();
                s.host_for = None;
            }
            s.ws_roots = false;
            s.sel_ws = Some(id.clone());
            s.load_project_skills(&id);
        }));
    }
    if !any {
        rows = rows.child(list_empty(t, &s.ws_filter, "No workspaces yet."));
    }
    // Where phones may create projects was a section under the page: a row of its own now.
    let roots = match s.project_roots.len() {
        0 => "None".to_string(),
        n => format!("{n} for your iPhone"),
    };
    let pinned = list_row(
        t,
        "ws-roots".into(),
        s.ws_roots,
        h,
        row().w(16.0).center().child(icon(&ic::PHONE, 15.0).color(if s.ws_roots && mac { Color::WHITE } else { t.text2 })),
        if mac { "Project folders" } else { "Project Folders" },
        trail(t, s.ws_roots, roots, false),
        |s| s.ws_roots = true,
    );
    // The folder picker would choose a folder on this computer; the host would never see it.
    let head = if s.admin { t.icon_button(&ic::PLUS, 14.0, "Add Folder…", |_, tx| pick_workspace_folder(tx)).key("ws-add") } else { el() };
    let note = (!s.admin).then(|| footnote(t, "Folders are added on the host's own computer."));
    let (title, actions, body) = match selected.as_ref().and_then(|id| s.workspace(id)) {
        _ if s.ws_roots => project_roots(s, t),
        Some(w) => {
            let quick = w.kind == WorkspaceKind::Scratch;
            let sub = if quick { sub_text(t, "Built in") } else { t.mono_small(tilde(&w.path)).truncate() };
            let mut actions = vec![];
            if s.admin && !quick {
                let id = w.workspace_id.clone();
                actions.push(
                    t.icon_act(&ic::TRASH, "Remove Workspace", move |s| {
                        s.act("Remove workspace", m::WORKSPACE_REMOVE, json!({"workspace_id": id}), Refresh::Workspaces);
                        s.sel_ws = None;
                    })
                    .key("ws-remove"),
                );
            }
            (title_block(t, ws_name(w), Some(sub)), actions, workspace_detail(s, w, t, l))
        }
        None => (title_block(t, "Workspaces", None), vec![], col().w_full().child(t.small("No workspaces yet."))),
    };
    ListPage { head, filter: filter_field(t, "ws-filter", &s.ws_filter, "Filter", |s| &mut s.ws_filter), rows, note, pinned: Some(pinned), title, actions, body: col().key("workspaces").w_full().child(body) }
}

/// A workspace's extra hosts: by site in a box no taller than a screenful, however many
/// there are, with a filter over it. A site with several hosts is one line until opened.
fn extra_hosts(s: &App, w: &Workspace, t: &Theme) -> El {
    let mac = t.mac();
    let edit = s.admin;
    let id = w.workspace_id.clone();
    let all = &w.network.custom_hosts;
    let sites = crate::hosts::group(all);
    let q = s.host_filter.text.trim().to_lowercase();
    let pad = if mac { 10.0 } else { 12.0 };
    let (row_h, host_h) = if mac { (30.0, 26.0) } else { (38.0, 34.0) };
    let mono = || TextStyle::new(if mac { 12.0 } else { 13.0 }, 400.0).mono();
    // Sends the workspace's network with `hosts` in place of the ones it has.
    let put = |what: &'static str, hosts: Vec<String>| {
        let (id, mut net) = (id.clone(), w.network.clone());
        net.custom_hosts = hosts;
        move |s: &mut App| s.act(what, m::WORKSPACE_UPDATE, json!({"workspace_id": id, "network": net}), Refresh::Workspaces)
    };
    let remove = |gone: &[String], label: String| {
        let rest: Vec<String> = all.iter().filter(|h| !gone.contains(h)).cloned().collect();
        row().role("button").label(label.clone()).help(label).focusable(true).on_press(put("Remove host", rest)).child(icon(&ic::XMARK_CIRCLE, 12.0).color(Color::WHITE.alpha(0.3)))
    };
    let host_row = |h: &String, indent: f32| {
        let mut r = row()
            .w_full()
            .h(host_h)
            .pl(indent)
            .pr(pad)
            .gap(8.0)
            .center_y()
            .hover(Color::WHITE.alpha(0.04))
            .help(h.clone())
            // A name longer than the line ends in an ellipsis; its button stays.
            .child(text(h.clone()).font(mono()).color(if indent > 26.0 { t.text2 } else { t.text }).truncate().shrink().min_w(0.0));
        if h.starts_with("*.") {
            r = r.child(t.small("every subdomain"));
        }
        r = r.child(el().grow(1.0));
        if edit {
            r = r.child(remove(std::slice::from_ref(h), format!("Remove {h}")));
        }
        r
    };
    let mut list = col().key(format!("{id}-hosts")).w_full().max_h(row_h * 12.0).shrink().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).role("list");
    let (mut shown, mut shown_sites) = (0, 0);
    for site in &sites {
        // Typing a site's name shows all of it; anything else, the hosts that have it.
        let hosts: Vec<&String> = site.hosts.iter().filter(|h| q.is_empty() || site.name.contains(&q) || h.contains(&q)).collect();
        if hosts.is_empty() {
            continue;
        }
        shown += hosts.len();
        shown_sites += 1;
        if site.hosts.len() < 2 {
            list = list.child(host_row(hosts[0], 26.0));
            continue;
        }
        let key = format!("hosts-{id}-{}", site.name);
        let open = !q.is_empty() || s.expanded.contains(&key);
        let k2 = key.clone();
        let mut head = row()
            .key(key)
            .w_full()
            .h(row_h)
            .px(pad)
            .gap(8.0)
            .center_y()
            .role("button")
            .label(format!("{} {}'s {} hosts", if open { "Hide" } else { "Show" }, site.name, site.hosts.len()))
            .focusable(true)
            .hover(Color::WHITE.alpha(0.05))
            .hover_group()
            .on_press(move |s: &mut App| {
                if !s.expanded.remove(&k2) {
                    s.expanded.insert(k2.clone());
                }
            })
            .child(row().w(8.0).center().child(icon(if open { &ic::CHEVRON_D } else { &ic::CHEVRON_R }, 8.0).color(t.text2)))
            .child(text(site.name.clone()).font(mono()).color(t.text).truncate().shrink().min_w(0.0))
            .child(t.small(format!("{} hosts", site.hosts.len())))
            .child(el().grow(1.0));
        if edit {
            // One entry in place of the site's hosts, where that allows no one else's.
            if crate::hosts::can_merge(site) {
                let label = format!("Allow *.{} Instead", site.name);
                head = head.child(
                    row()
                        .key(format!("merge-{id}-{}", site.name))
                        .h(if mac { 20.0 } else { 26.0 })
                        .px(8.0)
                        .center_y()
                        .radius(t.btn_radius)
                        .fill(t.control)
                        .role("button")
                        .label(label.clone())
                        .help("Every subdomain of this site, in place of the ones listed")
                        .focusable(true)
                        .group_opacity(0.0, 1.0)
                        // In a narrow column a long site's offer ends in an ellipsis.
                        .shrink()
                        .min_w(0.0)
                        .on_press(put("Change network rules", crate::hosts::merged(all, site)))
                        .child(text(label).font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0)).color(t.text).truncate().shrink().min_w(0.0)),
                );
            }
            head = head.child(remove(&site.hosts, format!("Remove {}'s {} hosts", site.name, site.hosts.len())));
        }
        list = list.child(head);
        if open {
            for h in hosts {
                list = list.child(host_row(h, 27.0));
            }
        }
    }
    let editing = s.host_for.as_deref() == Some(w.workspace_id.as_str());
    let add_host = if !edit {
        el()
    } else if editing {
        let idh = id.clone();
        row().key(format!("{id}-host-field")).w(220.0).shrink().min_w(120.0).child(
            t.field_submit(&s.custom_host, "api.example.com", |s| &mut s.custom_host, move |s: &mut App, _: &mut Tx| {
                let h = s.custom_host.text.trim().to_string();
                if !h.is_empty() {
                    s.act("Add host", m::WORKSPACE_UPDATE, json!({"workspace_id": idh, "add_custom_host": h}), Refresh::Workspaces);
                }
                s.custom_host.clear();
                s.host_for = None;
            }),
        )
    } else {
        let idh = id.clone();
        t.small_button("Add Host…", move |s| {
            s.host_for = Some(idh.clone());
            s.custom_host = rune::TextEdit::new("");
            s.custom_host.focused = true;
        })
        .key(format!("{id}-add-host"))
    };
    let count = if q.is_empty() { crate::hosts::count_line(all.len(), sites.len()) } else { format!("{shown} of {}", all.len()) };
    let mut bar = row().w_full().gap(8.0).padding(8.0).center_y();
    bar = if all.is_empty() { bar.child(t.small("None yet.").grow(1.0)) } else { bar.child(row().grow(1.0).min_w(0.0).child(filter_field(t, &format!("{id}-host-filter"), &s.host_filter, "Filter hosts", |s| &mut s.host_filter))) };
    let mut b = col().w_full().radius(t.box_radius).fill(t.boxed).clip_rounded(t.box_radius).child(bar.child(add_host));
    if mac {
        b = b.border(0.5, t.sep);
    }
    if shown_sites > 0 {
        b = b.child(t.hairline(0.0)).child(list);
    } else if !all.is_empty() {
        b = b.child(t.hairline(0.0)).child(row().w_full().px(pad).py(10.0).child(t.small("No hosts match.")));
    }
    let mut head = row().w_full().gap(8.0).center_y().child(t.group_title(if mac { "Extra hosts" } else { "Extra Hosts" })).child(t.faint("*.example.com allows every subdomain").truncate().grow(1.0).min_w(0.0));
    if !all.is_empty() {
        head = head.child(t.small(count));
    }
    col().key(format!("{id}-extra-hosts")).w_full().gap(6.0).child(head).child(b)
}

fn workspace_detail(s: &App, w: &Workspace, t: &Theme, l: Lay) -> El {
    let mac = t.mac();
    let quick = w.kind == WorkspaceKind::Scratch;
    let id = w.workspace_id.clone();
    // A paired connection may look, not change: the host refuses updates anyway.
    let edit = s.admin;
    let preset = |p: NetworkPreset, name: &str, detail: &str| {
        let on = w.network.presets.contains(&p);
        let net = w.network.clone();
        let id = id.clone();
        let control = if edit {
            t.switch(on, name, move |s: &mut App| {
                let mut net = net.clone();
                if on {
                    net.presets.retain(|x| *x != p);
                } else {
                    net.presets.push(p);
                }
                s.act("Change network rules", m::WORKSPACE_UPDATE, json!({"workspace_id": id, "network": net}), Refresh::Workspaces);
            })
        } else {
            t.switch_dimmed(on, name)
        };
        form_row(t, name, Some(detail.to_string()), control.key(format!("{}-{:?}", w.workspace_id, p)))
    };
    let net = t.group(
        vec![
            preset(NetworkPreset::Web, "Open web", "Any public site. Your local network stays blocked."),
            preset(NetworkPreset::Packages, "Package registries", "npm, PyPI, crates.io, Go modules"),
            preset(NetworkPreset::Github, "GitHub", "github.com, its API and downloads"),
        ],
        if mac { 12.0 } else { 0.0 },
    );
    let mut conns = vec![];
    for c in &s.connectors {
        let on = w.connectors.contains(&c.connector_id);
        let (idc, cid) = (id.clone(), c.connector_id.clone());
        let current = w.connectors.clone();
        let box_el = if edit {
            t.checkbox(on, &c.name, move |s: &mut App| {
                let mut list = current.clone();
                if on {
                    list.retain(|x| *x != cid);
                } else {
                    list.push(cid.clone());
                }
                s.act("Change connectors", m::WORKSPACE_UPDATE, json!({"workspace_id": idc, "connectors": list}), Refresh::Workspaces);
            })
        } else {
            t.checkbox_dimmed(on, &c.name)
        };
        conns.push(check_row(t, box_el.key(format!("{}-{}", w.workspace_id, c.connector_id)), c.name.clone(), format!("{} tools", c.tools.len())));
    }
    let conns = if conns.is_empty() { t.group(vec![form_row(t, "No connectors", Some("Add one in the Connectors tab.".into()), el())], 0.0) } else { plain_group(t, conns) };
    let gap = if mac { 6.0 } else { 10.0 };
    let mut main = col().w_full().gap(gap);
    if s.adding_workspace {
        // No folder picker here (no portal): the path is typed.
        let add = |s: &mut App| {
            let p = s.ws_path.text.trim().to_string();
            if !p.is_empty() {
                s.add_workspace_path(&p, false);
            }
            s.ws_path.clear();
            s.adding_workspace = false;
        };
        main = main
            .child(t.group(
                vec![form_row(
                    t,
                    "Add a folder",
                    Some("A repo or plain folder agents may read and change.".into()),
                    row().w(300.0).shrink().min_w(160.0).gap(6.0).center_y().child(t.field(&s.ws_path, "/path/to/project", |s| &mut s.ws_path)).child(t.small_button("Add", add)).child(t.small_button("Cancel", |s| s.adding_workspace = false)),
                )],
                0.0,
            ))
            .child(el().h(10.0));
    }
    if quick {
        main = main.child(t.small(format!("No project folder: each session gets a fresh, empty folder of its own (in {}).", tilde(&w.path))).wrap_anywhere()).child(el().h(6.0));
    }
    main = main.child(t.group_title("Network")).child(net).child(el().h(10.0)).child(extra_hosts(s, w, t)).child(footnote(t, "The agent's own provider hosts are always allowed."));
    if !s.admin {
        main = main.child(local_only(t, "Workspace settings"));
    }
    let mut side = col()
        .w_full()
        .gap(gap)
        .child(t.group_title(if mac { "New sessions" } else { "New Sessions" }))
        .child(t.group(vec![default_login_row(s, w, t)], 0.0))
        .child(el().h(10.0))
        .child(t.group_title("Connectors"))
        .child(conns);
    for part in [workspace_skills(s, w, t), workspace_memory(s, w, t)] {
        if !part.is_empty() {
            side = side.child(el().h(10.0)).children(part);
        }
    }
    two_col(t, l, main, side)
}

/// A workspace's memory: on or off for its sessions, and whether ending sessions suggest
/// memories. Nothing for a host from before memory.
fn workspace_memory(s: &App, w: &Workspace, t: &Theme) -> Vec<El> {
    if !s.host_has_memory() {
        return vec![];
    }
    let toggle = |on: bool, field: &'static str, key: &str| {
        let id = w.workspace_id.clone();
        let sw = if s.admin {
            t.switch(on, "On", move |s: &mut App| {
                let mut p = json!({"workspace_id": id});
                p[field] = json!(!on);
                s.act("Change memory", m::WORKSPACE_UPDATE, p, Refresh::Workspaces)
            })
        } else {
            t.switch_dimmed(on, "On")
        };
        sw.key(format!("{}-{key}", w.workspace_id))
    };
    let enabled = w.memory.enabled;
    let mut consolidate = form_row(
        t,
        "Auto-consolidate memory",
        Some("Automatically synthesize timeless project knowledge after ~5 substantive sessions end. Every update can be reverted in Memory.".into()),
        toggle(w.memory.auto_consolidate, "memory_auto_consolidate", "memory-auto-consolidate"),
    );
    if !enabled {
        consolidate = consolidate.opacity(0.5);
    }
    let rows = vec![
        form_row(
            t,
            "Workspace memory",
            Some("Sessions start with this workspace's Brief and Topic Index, and agents can read and update pages.".into()),
            toggle(enabled, "memory", "memory"),
        ),
        consolidate,
    ];
    vec![
        t.group_title("Memory"),
        t.group(rows, if t.mac() { 12.0 } else { 0.0 }),
        footnote(t, "Memory pages stay on this computer and are shared by every agent here. Read, edit, or revert changes in Memory."),
    ]
}

/// A workspace's skills: its project's own, and which of the approved ones are on here.
/// Nothing for a host from before skills.
fn workspace_skills(s: &App, w: &Workspace, t: &Theme) -> Vec<El> {
    if !s.host_has_skills() {
        return vec![];
    }
    let mac = t.mac();
    let id = w.workspace_id.clone();
    let mut rows = vec![];
    if w.kind != WorkspaceKind::Scratch {
        let found = match s.project_skills.get(&w.workspace_id) {
            Some(list) if !list.is_empty() => list.iter().map(|k| k.name.clone()).collect::<Vec<_>>().join(", "),
            Some(_) => "None in .claude/skills or .agents/skills".to_string(),
            None => "The skills in its .claude/skills and .agents/skills".to_string(),
        };
        let on = w.skills.project;
        let idp = id.clone();
        let sw = if s.admin {
            t.switch(on, "On", move |s: &mut App| s.act("Change skills", m::WORKSPACE_UPDATE, json!({"workspace_id": idp, "project_skills": !on}), Refresh::Workspaces))
        } else {
            t.switch_dimmed(on, "On")
        };
        rows.push(form_row(t, "The project's own", Some(found), sw.key(format!("{}-project-skills", w.workspace_id))));
    }
    let mut checks = vec![];
    for k in s.skills.iter().filter(|k| k.state != SkillState::New) {
        let on = k.everywhere || w.skills.enabled.contains(&k.skill_id);
        let (idw, kid) = (id.clone(), k.skill_id.clone());
        let current = w.skills.enabled.clone();
        // On everywhere is changed in Skills, not one workspace at a time.
        let box_el = if s.admin && !k.everywhere {
            t.checkbox(on, &k.name, move |s: &mut App| {
                let mut list = current.clone();
                list.retain(|x| *x != kid);
                if !on {
                    list.push(kid.clone());
                }
                s.act("Change skills", m::WORKSPACE_UPDATE, json!({"workspace_id": idw, "skills": list}), Refresh::Workspaces);
            })
        } else {
            t.checkbox_dimmed(on, &k.name)
        };
        let note = match k.state {
            _ if k.everywhere => "Everywhere",
            SkillState::Changed => "Changed since approval",
            SkillState::Missing => "Uninstalled",
            _ => "",
        };
        checks.push(check_row(t, box_el.key(format!("{}-{}", w.workspace_id, k.skill_id)), k.name.clone(), note.to_string()));
    }
    if !checks.is_empty() {
        rows.push(col().w_full().py(3.0).children(checks));
    } else {
        rows.push(form_row(t, "No approved skills", Some("Approve the ones you installed in the Skills tab.".into()), el()));
    }
    vec![
        t.group_title("Skills"),
        t.group(rows, if mac { 12.0 } else { 0.0 }),
        footnote(t, "Claude Code and Codex sessions started from now get these. A project's own skills come with it: open only projects you trust."),
    ]
}

/// Where paired phones may pick or create project folders: its toolbar and its page.
fn project_roots(s: &App, t: &Theme) -> (El, Vec<El>, El) {
    let mac = t.mac();
    let mut rows = vec![];
    for r in &s.project_roots {
        let mut e = row()
            .key(format!("root-{r}"))
            .w_full()
            .gap(8.0)
            .px(12.0)
            .py(if mac { 6.0 } else { 10.0 })
            .center_y()
            .role("listitem")
            .label(r.clone())
            .child(icon(&ic::FOLDER, 15.0).color(rune::color::hex("#5fb0ff").unwrap_or(t.accent)))
            .child(t.mono(tilde(r)).color(t.text).truncate().grow(1.0).min_w(0.0));
        if s.admin {
            let gone = r.clone();
            e = e.child(t.icon_act(&ic::TRASH, "Remove This Folder", move |s| {
                let rest: Vec<String> = s.project_roots.iter().filter(|x| **x != gone).cloned().collect();
                s.set_project_roots(rest);
            }));
        }
        rows.push(e);
    }
    if rows.is_empty() {
        rows.push(form_row(t, "None", Some("Phones can't create projects.".into()), el()));
    }
    let mut actions = vec![];
    if s.admin {
        actions.push(
            t.icon_button(&ic::PLUS, 14.0, "Add Project Folder…", |_: &mut App, tx: &mut Tx| {
                let options = rune::FileDialogOptions { title: "A folder your phone may create projects in".into(), ..Default::default() };
                tx.open_folder(options, |s: &mut App, result, _| match result {
                    Ok(Some(p)) => {
                        let mut roots = s.project_roots.clone();
                        roots.push(p.display().to_string());
                        s.set_project_roots(roots);
                    }
                    Ok(None) => {}
                    Err(e) => s.error = Some(format!("Could not open the folder picker: {e}")),
                });
            })
            .key("root-add"),
        );
    }
    let mut body = col().key("project-roots").w_full().max_w(640.0).gap(if mac { 6.0 } else { 10.0 }).child(t.group(rows, 0.0));
    body = body.child(footnote(t, if s.admin { "Your iPhone can start a project in a new folder inside any of these." } else { "Project folders are chosen on the host's own computer." }));
    let title = if mac { "Project folders" } else { "Project Folders" };
    (title_block(t, title, Some(sub_text(t, "Where your iPhone may create projects"))), actions, body)
}

// ---------------------------------------------------------------------------
// Skills
// ---------------------------------------------------------------------------

/// A skill's line in the list, and whether it wants attention.
fn skill_status(s: &App, k: &Skill) -> (String, bool) {
    match k.state {
        _ if k.problem.is_some() => ("Can't be used".into(), true),
        SkillState::New => ("Not approved".into(), false),
        SkillState::Changed => ("Changed since approval".into(), true),
        SkillState::Missing => ("Uninstalled".into(), true),
        SkillState::Approved if k.everywhere => ("On everywhere".into(), false),
        SkillState::Approved => match s.workspaces.iter().filter(|w| w.skills.enabled.contains(&k.skill_id)).count() {
            0 => ("Approved, off".into(), false),
            1 => ("On in 1 workspace".into(), false),
            n => (format!("On in {n} workspaces"), false),
        },
    }
}

/// The word at the end of a skill's row, and whether it wants attention.
fn skill_trail(s: &App, k: &Skill) -> (String, bool) {
    match k.state {
        _ if k.problem.is_some() => ("Can't be used".into(), true),
        SkillState::New => (String::new(), false),
        SkillState::Changed => ("Changed".into(), true),
        SkillState::Missing => ("Uninstalled".into(), true),
        SkillState::Approved if k.everywhere => ("Everywhere".into(), false),
        SkillState::Approved => match s.workspaces.iter().filter(|w| w.skills.enabled.contains(&k.skill_id)).count() {
            0 => ("Off".into(), false),
            1 => ("1 workspace".into(), false),
            n => (format!("{n} workspaces"), false),
        },
    }
}

fn skills(s: &App, t: &Theme, l: Lay) -> ListPage {
    let mac = t.mac();
    let selected = s.shown_skill().map(|k| k.skill_id.clone());
    let h = if mac { 28.0 } else { 36.0 };
    let shown: Vec<&Skill> = s.skills.iter().filter(|k| passes(&s.skill_filter, &k.name)).collect();
    // What wants you first, then what waits for approval, then what is in use.
    let part = |k: &Skill| if skill_trail(s, k).1 { 0 } else { 1 + (k.state != SkillState::New) as usize };
    let mut rows = list_rows();
    for (i, name) in ["Needs you", "Not approved", "Approved"].into_iter().enumerate() {
        let of: Vec<&Skill> = shown.iter().copied().filter(|k| part(k) == i).collect();
        if of.is_empty() {
            continue;
        }
        rows = rows.child(list_heading(t, format!("{name} · {}", of.len())));
        for k in of {
            let on = selected.as_deref() == Some(k.skill_id.as_str());
            let (word, warn) = skill_trail(s, k);
            let ink = if on && mac {
                Color::WHITE.alpha(0.85)
            } else if warn {
                t.warn
            } else if word == "Off" {
                t.text3
            } else {
                t.ok
            };
            // A ring until it is approved, a dot after.
            let glyph = if i == 1 { el().size(7.0, 7.0).radius(3.5).border(1.2, if on && mac { ink } else { t.text3 }) } else { el().size(7.0, 7.0).radius(3.5).fill(ink) };
            let id = k.skill_id.clone();
            rows = rows.child(list_row(t, format!("skill-row-{}", k.skill_id), on, h, glyph, &k.name, trail(t, on, word, warn), move |s| s.select_skill(&id)));
        }
    }
    if shown.is_empty() {
        rows = rows.child(list_empty(t, &s.skill_filter, "No skills installed."));
    }
    let head = t.faint(format!("{} installed", s.skills.len()));
    let (title, actions, body) = match s.shown_skill() {
        Some(k) => {
            let (st, warn) = skill_status(s, k);
            let mut actions = vec![];
            // Approving takes what is shown: only once it is here to read.
            if k.problem.is_none() && matches!(k.state, SkillState::New | SkillState::Changed) {
                let label = if k.state == SkillState::New { "Approve" } else { "Approve Change" };
                let read = s.skill_contents.as_ref().is_some_and(|c| c.skill_id == k.skill_id);
                actions.push(if s.admin && read { t.button(label, Btn::Primary, None, |s| s.approve_skill()).key("skill-approve") } else { t.button_dimmed(label, Btn::Primary, None) });
            }
            (title_block(t, &k.name, Some(sub_text(t, st).color(if warn { t.warn } else { t.text2 }))), actions, skill_detail(s, k, t, l))
        }
        None => (
            title_block(t, "Skills", None),
            vec![],
            col().w_full().max_w(640.0).gap(8.0).child(text("No Skills Installed").font(TextStyle::new(15.0, MEDIUM)).color(t.text)).child(
                t.small("Skills are folders of instructions agents load when a task calls for them. Install them in a terminal with npx skills add <repository> (they go in ~/.agents/skills), then approve them here.")
                    .wrap_anywhere(),
            ),
        ),
    };
    ListPage { head, filter: filter_field(t, "skill-filter", &s.skill_filter, "Filter", |s| &mut s.skill_filter), rows, note: None, pinned: None, title, actions, body: col().key("skills").w_full().child(body) }
}

/// A label and what it names, in a box of them (Folder, From, Files).
fn kv(t: &Theme, label: &str, value: El) -> El {
    let mac = t.mac();
    row().w_full().gap(10.0).px(if mac { 12.0 } else { 14.0 }).py(if mac { 8.0 } else { 12.0 }).items_start().child(row().w(if mac { 52.0 } else { 60.0 }).child(text(label.to_string()).font(t.font()).color(t.text2))).child(value.grow(1.0).min_w(0.0))
}

/// The chosen skill: what agents would read on one side; its approval, where it came from
/// and where it is on, on the other.
fn skill_detail(s: &App, k: &Skill, t: &Theme, l: Lay) -> El {
    let mac = t.mac();
    let pad = if mac { 12.0 } else { 14.0 };
    let gap = if mac { 6.0 } else { 10.0 };
    let id = k.skill_id.clone();
    let contents = s.skill_contents.as_ref().filter(|c| c.skill_id == k.skill_id);
    let approved = k.state != SkillState::New;

    let mut main = col().w_full().gap(gap);
    if !k.description.is_empty() {
        main = main.child(text(k.description.clone()).font(TextStyle::new(t.fs, 400.0).lh((t.fs * 1.45).round())).color(t.text).wrap_anywhere().selectable(true)).child(el().h(8.0));
    }
    if let Some(c) = contents {
        const SHOWN_TEXT: usize = 12_000;
        let mut body: String = c.text.chars().take(SHOWN_TEXT).collect();
        if body.len() < c.text.len() {
            body.push_str("\n…");
        }
        let mut page = col().w_full().px(if mac { 16.0 } else { 18.0 }).py(14.0).radius(t.box_radius).fill(Color::BLACK.alpha(0.22)).clip_rounded(t.box_radius).child(pre(t, body));
        if mac {
            page = page.border(0.5, t.sep);
        }
        main = main
            .child(row().w_full().gap(8.0).center_y().child(t.group_title(if approved { "SKILL.md · as it is installed now" } else { "SKILL.md · what agents would get" })).child(el().grow(1.0)).child(t.faint(format!("{} lines", c.text.lines().count()))))
            .child(page);
    } else if k.state != SkillState::Missing && k.problem.is_none() && s.admin {
        main = main.child(t.faint("Reading the skill…"));
    }

    let status = match (&k.problem, k.state) {
        (Some(p), _) => form_row(t, "Can't be used", Some(p.clone()), el()),
        (None, SkillState::New) => form_row(t, "Not approved", Some("No session is given it, or can read it where it is installed.".into()), el()),
        (None, SkillState::Approved) => form_row(t, "Approved", k.approved_at.map(|at| format!("{} ago. Sessions get the copy taken then.", short_age(at, t.look))), el()),
        (None, SkillState::Changed) => form_row(t, "Changed since you approved it", Some("Claude Code sessions keep the copy you approved, and Codex sessions get none, until you approve what it is now.".into()), el()),
        (None, SkillState::Missing) => form_row(t, "No longer installed", Some("Sessions keep the copy you approved.".into()), el()),
    };
    let mut side = col().w_full().gap(gap).child(t.group_title("Status")).child(t.group(vec![status], 0.0));

    let warnings = contents.map(|c| &c.warnings).unwrap_or(&k.warnings);
    if !warnings.is_empty() {
        let lines = warnings.iter().map(|w| row().w_full().px(pad).py(if mac { 7.0 } else { 10.0 }).child(t.small(w.clone()).color(t.warn).wrap_anywhere().grow(1.0).min_w(0.0))).collect();
        side = side.child(el().h(10.0)).child(t.group_title(if mac { "Worth knowing" } else { "Worth Knowing" })).child(t.group(lines, pad));
    }

    let mut installed = vec![kv(t, "Folder", t.mono(k.path.clone()).color(t.text).wrap_anywhere())];
    if let Some(src) = &k.source {
        installed.push(kv(t, "From", t.label(src.clone()).wrap_anywhere()));
    }
    if let Some(c) = contents {
        const SHOWN_FILES: usize = 12;
        let mut files = col().w_full().gap(3.0);
        for f in c.files.iter().take(SHOWN_FILES) {
            files = files.child(row().w_full().gap(8.0).center_y().child(t.mono_small(f.path.clone()).color(t.text).truncate().grow(1.0).min_w(0.0)).child(if f.script { t.small("Script").color(t.warn) } else { el() }).child(t.faint(crate::view::human_size(f.bytes))));
        }
        if c.files.len() > SHOWN_FILES {
            files = files.child(t.faint(format!("and {} more", c.files.len() - SHOWN_FILES)));
        }
        installed.push(kv(t, "Files", files));
    }
    side = side.child(el().h(10.0)).child(t.group_title("Installed")).child(t.group(installed, pad));

    // Where it is on: every workspace, or the ones ticked. Nowhere until it is approved.
    let live = approved && s.admin;
    let (everywhere, ide) = (k.everywhere, id.clone());
    let sw = if live {
        t.switch(everywhere, "On", move |s: &mut App| s.act("Change skill", m::SKILL_UPDATE, json!({"skill_id": ide, "everywhere": !everywhere}), Refresh::Skills))
    } else {
        t.switch_dimmed(approved && everywhere, "On")
    };
    let mut places = vec![];
    for w in &s.workspaces {
        let on = approved && (k.everywhere || w.skills.enabled.contains(&k.skill_id));
        let (idw, kid) = (w.workspace_id.clone(), k.skill_id.clone());
        let current = w.skills.enabled.clone();
        let name = ws_name(w).to_string();
        let box_el = if live && !k.everywhere {
            t.checkbox(on, &name, move |s: &mut App| {
                let mut list = current.clone();
                list.retain(|x| *x != kid);
                if !on {
                    list.push(kid.clone());
                }
                s.act("Change skills", m::WORKSPACE_UPDATE, json!({"workspace_id": idw, "skills": list}), Refresh::Skills);
            })
        } else {
            t.checkbox_dimmed(on, &name)
        };
        places.push(check_row(t, if approved { box_el.key(format!("{}-in-{}", k.skill_id, w.workspace_id)) } else { box_el }, name, String::new()));
    }
    let every = form_row(t, "In every workspace", None, if approved { sw.key(format!("{}-everywhere", k.skill_id)) } else { sw });
    let mut on_in = vec![every];
    if !places.is_empty() {
        on_in.push(col().w_full().py(3.0).children(places));
    }
    let mut on_in = col().w_full().gap(gap).child(t.group_title(if mac { "Where it is on" } else { "Where It Is On" })).child(t.group(on_in, pad));
    if !approved {
        on_in = on_in.opacity(0.45);
    }
    side = side.child(el().h(10.0)).child(on_in);

    side = side.child(footnote(t, "Approving keeps a copy of exactly these files; links inside a skill are never followed. Anything a skill has the agent run, runs in the session's sandbox like the rest of its work."));
    if approved && s.admin {
        let idr = id.clone();
        side = side.child(
            row().w_full().pt(4.0).child(
                t.button("Revoke Approval", Btn::Destructive, None, move |s| {
                    s.act("Revoke skill", m::SKILL_REVOKE, json!({"skill_id": idr}), Refresh::Skills);
                })
                .key("skill-revoke"),
            ),
        );
    }
    if !s.admin {
        side = side.child(local_only(t, "Skills"));
    }
    side = side.child(el().h(4.0)).child(footnote(
        t,
        "Skills in ~/.agents/skills (where npx skills add puts them), ~/.claude/skills and ~/.codex/skills are listed. None reaches a session until you approve it, and then as the copy taken when you did. Claude Code and Codex sessions get them; each workspace also has its project's own.",
    ));
    col().key(format!("skill-{}", k.skill_id)).w_full().child(two_col(t, l, main, side))
}

// ---------------------------------------------------------------------------
// Connectors
// ---------------------------------------------------------------------------

/// A service's icon from its `data:` URL, clipped to the badge's rounded square.
fn icon_badge(url: Option<&str>, size: f32) -> Option<El> {
    let px = crate::brand::data_url_pixels(url?)?;
    let r = (size * 0.24).round();
    Some(el().size(size, size).radius(r).clip_rounded(r).pixels(&px))
}

fn conn_badge(t: &Theme, c: &Connector, size: f32) -> El {
    if let Some(b) = icon_badge(c.icon.as_deref(), size) {
        return b;
    }
    if c.name.to_lowercase().contains("github") || c.url.contains("github") {
        return row().size(size, size).radius((size * 0.24).round()).center().fill(rune::color::hex("#24292f").unwrap_or(Color::BLACK)).child(icon(&ic::GITHUB, size * 0.6).color(Color::WHITE));
    }
    let palette = ["#4b3a8c", "#0f766e", "#9a3412", "#1d4ed8", "#7e22ce"];
    let i = c.name.bytes().map(|b| b as usize).sum::<usize>() % palette.len();
    t.badge_letter(c.name.chars().next().unwrap_or('?').to_ascii_uppercase(), rune::color::hex(palette[i]).unwrap_or(Color::BLACK), Color::WHITE, size)
}

fn conn_status(s: &App, c: &Connector) -> (String, bool) {
    if s.signing_in.contains_key(&c.connector_id) {
        return ("Waiting for the browser…".into(), true);
    }
    let n = c.tools.len();
    match c.status.as_str() {
        "ok" if c.auth == ConnectorAuth::None => (format!("No sign-in · {n} tools"), false),
        "ok" => (format!("Signed in · {n} tools"), false),
        "needs_sign_in" => ("Sign-in needed".into(), true),
        "error" => ("Error".into(), true),
        _ => ("Checking…".into(), false),
    }
}

/// The word at the end of a connector's row, and whether it wants attention.
fn conn_trail(s: &App, c: &Connector) -> (String, bool) {
    if s.signing_in.contains_key(&c.connector_id) {
        return ("Waiting…".into(), true);
    }
    match c.status.as_str() {
        "needs_sign_in" => ("Sign in".into(), true),
        "error" => ("Error".into(), true),
        _ => (c.tools.len().to_string(), false),
    }
}

fn connectors(s: &App, t: &Theme, l: Lay) -> ListPage {
    let mac = t.mac();
    let selected = s.sel_conn.clone().filter(|id| s.connectors.iter().any(|c| &c.connector_id == id)).or_else(|| s.connectors.first().map(|c| c.connector_id.clone()));
    let builtins = s.conn_builtins && !s.builtins.is_empty();
    let h = if mac { 32.0 } else { 40.0 };
    let shown: Vec<&Connector> = s.connectors.iter().filter(|c| passes(&s.conn_filter, &c.name)).collect();
    // What wants you first, then what is on, then what is off.
    let part = |c: &Connector| if conn_trail(s, c).1 { 0 } else { 1 + !c.enabled as usize };
    let mut rows = list_rows();
    for (i, name) in ["Needs you", "On", "Off"].into_iter().enumerate() {
        let of: Vec<&Connector> = shown.iter().copied().filter(|c| part(c) == i).collect();
        if of.is_empty() {
            continue;
        }
        rows = rows.child(list_heading(t, format!("{name} · {}", of.len())));
        for c in of {
            let on = !s.adding_connector && !builtins && selected.as_deref() == Some(c.connector_id.as_str());
            let (word, warn) = conn_trail(s, c);
            let id = c.connector_id.clone();
            let mut r = list_row(t, format!("conn-{}", c.connector_id), on, h, conn_badge(t, c, 20.0), &c.name, trail(t, on, word, warn), move |s| {
                if s.sel_conn.as_deref() != Some(id.as_str()) {
                    s.renaming = None;
                    s.rename_error = None;
                    s.tool_filter.clear();
                }
                s.sel_conn = Some(id.clone());
                s.conn_builtins = false;
                s.close_add_connector();
            });
            if i == 2 && !on {
                r = r.opacity(0.55);
            }
            rows = rows.child(r);
        }
    }
    if shown.is_empty() {
        rows = rows.child(list_empty(t, &s.conn_filter, "No connectors yet."));
    }
    // The host's own tools were a section under the page: a row of their own now.
    let pinned = (!s.builtins.is_empty()).then(|| {
        let badge = row().size(20.0, 20.0).radius(5.0).center().fill(Color::WHITE.alpha(0.12)).child(icon(&ic::TAB_GENERAL, 13.0).color(t.text));
        list_row(t, "conn-builtins".into(), builtins, h, badge, if mac { "Built-in tools" } else { "Built-in Tools" }, trail(t, builtins, s.builtins.len().to_string(), false), |s| {
            s.close_add_connector();
            s.renaming = None;
            s.rename_error = None;
            s.conn_builtins = true;
        })
    });
    let head = if s.admin { t.icon_button(&ic::PLUS, 14.0, "Add a Connector…", |s, _| s.open_add_connector()).key("conn-add") } else { el() };
    let note = (!s.admin).then(|| footnote(t, "Connectors are added on the host's own computer."));
    let chosen = selected.as_ref().and_then(|id| s.connectors.iter().find(|c| &c.connector_id == id));
    let (title, actions, body) = match chosen {
        _ if builtins => (title_block(t, if mac { "Built-in tools" } else { "Built-in Tools" }, Some(sub_text(t, "AgentOS's own tools"))), vec![], builtin_tools(s, t).max_w(640.0)),
        Some(c) if !s.adding_connector => connector_detail(s, c, t, l),
        _ if s.admin => (title_block(t, "Add a Connector", None), vec![], add_connector(s, t).max_w(640.0)),
        _ => (title_block(t, "Connectors", None), vec![], col().w_full().child(t.small("No connectors yet."))),
    };
    ListPage { head, filter: filter_field(t, "conn-filter", &s.conn_filter, "Filter", |s| &mut s.conn_filter), rows, note, pinned, title, actions, body: col().key("connectors").w_full().child(body) }
}

/// A built-in tool's policy, as its pop-up shows it (in the case the tab's other pop-ups use).
fn builtin_policy_name(_t: &Theme, p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "Don't Ask",
        _ => "Ask First",
    }
}

/// The host's own tools (opening pull requests, pushing, installing, running commands):
/// whether each asks before it runs. Installing always asks; so does a force-push, whatever
/// Push says; commands ask unless listed under Run commands (each with Ask First to undo).
fn builtin_tools(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let rows = s
        .builtins
        .iter()
        .flat_map(|b| {
            let mut rows = vec![builtin_row(s, t, b)];
            for rule in &b.allowed {
                let shown = format!("{} \u{2026}", rule.join(" "));
                let (r, key) = (rule.clone(), format!("allowed-{}", rule.join("-")));
                let names = col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(pre(t, shown.clone()))
                    .child(t.small("Runs without asking"));
                let undo = if s.admin {
                    t.button("Ask First", Btn::Default, None, move |s| s.forget_command(&r)).key(key.clone()).label(format!("Ask first before {shown}"))
                } else {
                    el()
                };
                rows.push(row().w_full().gap(10.0).pl(if mac { 28.0 } else { 30.0 }).pr(if mac { 12.0 } else { 14.0 }).py(if mac { 6.0 } else { 10.0 }).center_y().child(names).child(undo).key(format!("row-{key}")));
            }
            rows
        })
        .collect();
    let note = if s.admin {
        "AgentOS's own tools run on this computer as you, outside the sandbox, with your git and GitHub CLI logins. Shells, interpreters and build tools always ask."
    } else {
        "These run on the host itself; their policy is set on the host's own computer."
    };
    col().w_full().gap(if mac { 6.0 } else { 8.0 }).child(t.group(rows, if mac { 12.0 } else { 0.0 })).child(footnote(t, note))
        .key("builtin-tools")
}

/// One built-in tool: its title, what it does, and Ask First / Don't Ask (or Always Asks).
fn builtin_row(s: &App, t: &Theme, b: &BuiltinTool) -> El {
    let trailing = if b.can_auto {
        let key = format!("builtin-{}", b.name);
        let (k2, name, current) = (key.clone(), b.name.clone(), b.policy);
        let label = builtin_policy_name(t, b.policy);
        let mut popup = popup_button(t, key, label).label(format!("{}: {label}", b.title));
        if s.admin {
            let names = [builtin_policy_name(t, ToolPolicy::Ask), builtin_policy_name(t, ToolPolicy::Auto)];
            popup = popup.on_press_tx(move |s: &mut App, tx: &mut Tx| {
                if rune::popup_menu_supported() {
                    let menu = [ToolPolicy::Ask, ToolPolicy::Auto]
                        .into_iter()
                        .zip(names)
                        .fold(rune::PopupMenu::new(), |m, (p, n)| m.item(rune::PopupItem::new(policy_id(p), n).checked(p == current)));
                    let name = name.clone();
                    tx.popup_menu(menu, k2.clone(), move |s: &mut App, picked, _| {
                        if let Some(p) = picked.and_then(policy_of).filter(|p| *p != current) {
                            s.set_builtin_policy(&name, p);
                        }
                    });
                } else {
                    s.set_builtin_policy(&name, if current == ToolPolicy::Auto { ToolPolicy::Ask } else { ToolPolicy::Auto });
                }
            });
        } else {
            popup = popup.disabled(true).opacity(0.55);
        }
        popup
    } else {
        t.small("Always Asks").key(format!("builtin-{}", b.name))
    };
    form_row(t, &b.title, Some(b.description.clone()), trailing).key(format!("builtin-row-{}", b.name))
}

fn add_connector(s: &App, t: &Theme) -> El {
    if s.add_manual {
        return add_by_url(s, t);
    }
    let mac = t.mac();
    let input = rune::text_input(&s.conn_search, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("conn-search-field")
        .label("Search MCP servers")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Linear, Sentry, Notion…", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.conn_search)
        .on_input_change(|s: &mut App, tx: &mut Tx| {
            s.search_edited(std::time::Instant::now());
            tx.wake_after(crate::model::SEARCH_DEBOUNCE);
        })
        .on_submit(|s: &mut App, tx: &mut Tx| {
            // Return searches now.
            if !s.conn_search.text.trim().is_empty() {
                s.search_due = Some(std::time::Instant::now());
                tx.wake_after(std::time::Duration::ZERO);
            }
        });
    let mut field = row()
        .key("conn-search")
        .w_full()
        .h(if mac { 26.0 } else { 36.0 })
        .px(if mac { 8.0 } else { 10.0 })
        .gap(if mac { 6.0 } else { 8.0 })
        .center_y()
        .radius(t.btn_radius)
        .fill(t.field)
        .child(icon(&ic::SEARCH, if mac { 12.0 } else { 14.0 }).color(t.text2))
        .child(input);
    if mac {
        field = field.border(0.5, t.field_border);
    }
    if !s.conn_search.text.is_empty() {
        field = field.child(row().role("button").label("Clear search").help("Clear search").on_press(|s: &mut App| {
            s.conn_search.replace_text("");
            s.search_edited(std::time::Instant::now());
        }).child(icon(&ic::XMARK_CIRCLE, 13.0).color(t.text3)));
    }
    if s.conn_search.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }

    let q = s.conn_search.text.trim();
    let mut results: Vec<El> = vec![];
    let status: Option<El> = if q.is_empty() {
        Some(footnote(t, "Search the integrations.sh catalog of remote MCP servers."))
    } else if s.searching || s.search_due.is_some() || s.search_query != q {
        Some(row().key("conn-searching").gap(6.0).center_y().child(icon(&ic::SPINNER, 12.0).color(t.text2).looping(rune::LoopSpec::rotation(0.9))).child(t.small("Searching…")))
    } else if let Some(e) = &s.search_error {
        Some(text(format!("Couldn't search the catalog: {e}")).font(t.font_small()).color(t.danger).wrap_anywhere())
    } else if s.suggestions.is_empty() {
        Some(t.small(format!("No servers match \u{201c}{q}\u{201d}. Enter its URL instead.")).wrap_anywhere())
    } else {
        None
    };
    for (i, sug) in s.suggestions.iter().enumerate().filter(|_| status.is_none()) {
        results.push(suggestion_row(t, i, sug));
    }
    let manual = text("Enter a URL Instead…")
        .key("conn-manual")
        .font(TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0))
        .color(t.accent_text)
        .role("button")
        .label("Enter a URL instead")
        .focusable(true)
        .on_press(|s: &mut App| {
            s.add_manual = true;
            // Carry over what was typed when it looks like an address.
            let q = s.conn_search.text.trim().to_string();
            if q.contains('.') && !q.contains(' ') {
                s.conn_url.replace_text(&q);
            }
            s.conn_url.focused = true;
        });
    let mut c = col().key("add-connector").w_full().gap(8.0).child(field);
    if let Some(st) = status {
        c = c.child(st.pt(2.0));
    }
    if !results.is_empty() {
        c = c.child(t.group(results, if mac { 46.0 } else { 0.0 }).key("conn-results"));
    }
    c.child(footnote(t, "Servers that need an account open your browser to sign in. New connectors are on in every workspace. For two accounts on one service, add it twice and rename each (work, personal)."))
        .child(row().w_full().gap(8.0).center_y().child(manual).child(el().grow(1.0)).child(t.button("Cancel", Btn::Default, None, |s| s.close_add_connector())))
}

/// One catalog result: icon, name and domain, one line of description. Ones that need an API
/// key are shown but can't be picked yet.
fn suggestion_row(t: &Theme, i: usize, sug: &ConnectorSuggestion) -> El {
    let mac = t.mac();
    let ok = crate::model::suggestion_supported(sug);
    let size = if mac { 28.0 } else { 32.0 };
    let badge = icon_badge(sug.icon.as_deref(), size).unwrap_or_else(|| {
        let palette = ["#4b3a8c", "#0f766e", "#9a3412", "#1d4ed8", "#7e22ce"];
        let n = sug.name.bytes().map(|b| b as usize).sum::<usize>() % palette.len();
        t.badge_letter(sug.name.chars().next().unwrap_or('?').to_ascii_uppercase(), rune::color::hex(palette[n]).unwrap_or(Color::BLACK), Color::WHITE, size)
    });
    let detail = if ok { sug.description.clone().unwrap_or_else(|| sug.url.clone()) } else { "Needs an API key — not supported yet".to_string() };
    let names = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .child(row().gap(6.0).center_y().min_w(0.0).child(t.strong(sug.name.clone()).truncate().shrink()).child(t.faint(sug.domain.clone()).truncate().shrink()))
        .child(text(detail).font(t.font_small()).color(if ok { t.text2 } else { t.text3 }).truncate());
    let mut r = row()
        .key(format!("sug-{i}"))
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .px(if mac { 10.0 } else { 14.0 })
        .py(if mac { 7.0 } else { 10.0 })
        .center_y()
        .role("button")
        .label(format!("Add {}", sug.name))
        .help(sug.url.clone())
        .child(badge)
        .child(names);
    if ok {
        let sg = sug.clone();
        r = r.focusable(true).hover(Color::WHITE.alpha(0.04)).on_press(move |s: &mut App| s.add_suggestion(&sg)).child(t.small_button("Add", {
            let sg = sug.clone();
            move |s| s.add_suggestion(&sg)
        }));
    } else {
        r = r.disabled(true).opacity(0.55);
    }
    r
}

/// Add by address: the URL and an optional name. How it signs in is the host's to find out.
fn add_by_url(s: &App, t: &Theme) -> El {
    let w = if t.mac() { 300.0 } else { 320.0 };
    let rows = vec![
        form_row(t, "Server URL", Some("A remote MCP server".into()), row().w(w).child(t.field_submit(&s.conn_url, "https://mcp.sentry.dev/mcp", |s| &mut s.conn_url, |s: &mut App, _: &mut Tx| s.add_connector()))),
        form_row(t, "Name", Some("Optional; agents see it in tool names".into()), row().w(w).child(t.field_submit(&s.conn_name, "e.g. work", |s| &mut s.conn_name, |s: &mut App, _: &mut Tx| s.add_connector()))),
    ];
    let back = text("Search Instead")
        .font(TextStyle::new(if t.mac() { 12.0 } else { 14.0 }, 400.0))
        .color(t.accent_text)
        .role("button")
        .label("Search the catalog instead")
        .focusable(true)
        .on_press(|s: &mut App| {
            s.add_manual = false;
            s.conn_search.focused = true;
        });
    col()
        .key("add-connector")
        .w_full()
        .gap(8.0)
        .child(t.group(rows, 12.0))
        .child(footnote(t, "If the server needs an account, your browser opens so you can sign in."))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(back)
                .child(el().grow(1.0))
                .child(t.button("Cancel", Btn::Default, None, |s| s.close_add_connector()))
                .child(t.button("Add", Btn::Primary, None, |s| s.add_connector()).key("add-connector-button").default_button()),
        )
}

/// Renaming a connector in place: Return renames, Escape cancels, the host's refusal shows
/// under it.
fn rename_field(s: &App, c: &Connector, t: &Theme) -> El {
    let mac = t.mac();
    let id = c.connector_id.clone();
    let idk = id.clone();
    let input = rune::text_input(&s.rename, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("conn-rename-field")
        .label(format!("Name of {}", c.name))
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("e.g. work", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.rename)
        .on_submit(move |s: &mut App, _: &mut Tx| s.rename_connector(&idk))
        .on_input_key(|s: &mut App, ev: &rune::KeyEvent, _: &mut Tx| {
            if ev.key == rune::Key::Escape {
                s.renaming = None;
                s.rename_error = None;
                return true;
            }
            false
        });
    let failed = s.rename_error.as_ref().is_some_and(|(cid, _)| *cid == c.connector_id);
    let mut f = row().h(if mac { 24.0 } else { 34.0 }).w(if mac { 220.0 } else { 240.0 }).px(if mac { 7.0 } else { 10.0 }).center_y().radius(t.btn_radius).fill(t.field).child(input);
    if mac {
        f = f.border(0.5, if failed { t.danger } else { t.field_border });
    }
    f = f.box_shadow(rune::Shadow { spread: 3.0, color: if failed { t.danger.alpha(0.4) } else { t.focus }, ..Default::default() });
    let idr = id.clone();
    row()
        .key("conn-renaming")
        .gap(8.0)
        .center_y()
        .child(conn_badge(t, c, if mac { 26.0 } else { 30.0 }))
        .child(f)
        .child(t.small_button("Cancel", |s| {
            s.renaming = None;
            s.rename_error = None;
        }))
        .child(t.button("Rename", Btn::Primary, None, move |s| s.rename_connector(&idr)).key("conn-rename-save").h(if mac { 22.0 } else { 34.0 }))
}

/// The chosen connector: its toolbar (name, address, what can be done to it) and its page,
/// the tools on one side and its account, defaults and workspaces on the other.
fn connector_detail(s: &App, c: &Connector, t: &Theme, l: Lay) -> (El, Vec<El>, El) {
    let mac = t.mac();
    let pad = if mac { 12.0 } else { 14.0 };
    let gap = if mac { 6.0 } else { 10.0 };
    let id = c.connector_id.clone();
    let signing = s.signing_in.get(&c.connector_id);
    let renaming = s.renaming.as_deref() == Some(c.connector_id.as_str());
    let title: El = if renaming {
        rename_field(s, c, t).key("settings-title")
    } else {
        let mut name = text(c.name.clone())
            .key("conn-name")
            .font(TextStyle::new(t.fs, MEDIUM).lh((t.fs * 1.2).round()))
            .color(t.text)
            .truncate()
            .role("button")
            .label(format!("Rename {}", c.name))
            .help(if s.admin { "Double-click to rename" } else { c.name.as_str() });
        if s.admin {
            let idr = id.clone();
            name = name.on_double_press(move |s: &mut App| s.start_rename(&idr));
        } else {
            name = name.disabled(true);
        }
        row()
            .key("settings-title")
            .gap(10.0)
            .center_y()
            .min_w(0.0)
            .child(conn_badge(t, c, if mac { 26.0 } else { 30.0 }))
            .child(col().min_w(0.0).shrink().child(name).child(t.mono_small(clip(c.url.trim_start_matches("https://"), 60)).truncate()))
    };
    let mut actions = vec![];
    if renaming {
        // The field has its own Cancel and Rename.
    } else if s.admin {
        match signing {
            Some(link) if !link.is_empty() => {
                let link = link.clone();
                actions.push(t.icon_act(&ic::GLOBE, "Open the browser again", move |s| s.open_queue.push(link.clone())));
            }
            Some(_) => {}
            None if c.status == "needs_sign_in" || (c.status == "error" && c.auth == ConnectorAuth::Oauth) => {
                let ids = id.clone();
                actions.push(t.button("Sign In…", Btn::Primary, None, move |s| s.sign_in(&ids)).key("sign-in"));
            }
            None => {}
        }
        let (idb, idf, idx, ide) = (id.clone(), id.clone(), id.clone(), id.clone());
        actions.push(t.icon_act(&ic::PENCIL, "Rename…", move |s| s.start_rename(&idb)).key("conn-rename"));
        actions.push(t.icon_act(&ic::REFRESH, "Refresh its tools", move |s| s.act("Refresh", m::CONNECTOR_REFRESH, json!({"connector_id": idf}), Refresh::Connectors)));
        actions.push(
            t.icon_act(&ic::TRASH, "Remove Connector", move |s| {
                s.act("Remove connector", m::CONNECTOR_REMOVE, json!({"connector_id": idx}), Refresh::Connectors);
                s.sel_conn = None;
            })
            .key("conn-remove"),
        );
        let enabled = c.enabled;
        actions.push(el().w(2.0));
        actions.push(
            t.switch(enabled, "On", move |s: &mut App| s.act("Turn connector on or off", m::CONNECTOR_UPDATE, json!({"connector_id": ide, "enabled": !enabled}), Refresh::Connectors))
                .key(format!("{}-enabled", c.connector_id)),
        );
    } else {
        actions.push(t.small(conn_status(s, c).0));
    }

    let mut main = col().w_full().gap(gap);
    if let Some(link) = signing.filter(|l| !l.is_empty()) {
        // Sign-in links can run to kilobytes; show the start and copy the rest.
        let link2 = link.clone();
        main = main
            .child(footnote(t, "Finish signing in in your browser. This updates by itself when you're done. If no browser opened, copy this link into one:"))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(t.mono_small(clip(link, 80)).grow(1.0).min_w(0.0))
                    .child(t.icon_action(&ic::LINK, "Copy the link", move |s, tx| {
                        tx.copy(link2.clone());
                        s.notice = Some("Copied sign-in link".into());
                    })),
            )
            .child(el().h(8.0));
    } else if c.status == "error" {
        if let Some(det) = &c.status_detail {
            main = main.child(text(det.clone()).font(t.font_small()).color(t.danger).wrap_anywhere()).child(el().h(8.0));
        }
    }
    let slug = if renaming {
        if let Some((_, why)) = s.rename_error.as_ref().filter(|(cid, _)| *cid == c.connector_id) {
            main = main.child(text(why.clone()).key("rename-error").font(t.font_small()).color(t.danger).wrap_anywhere()).child(el().h(8.0));
        }
        let new = s.rename.text.trim();
        let slug = connector_slug(if new.is_empty() { &c.name } else { new });
        format!("Sessions started after the rename see its tools as {slug}__tool. Running sessions keep {}__tool.", connector_slug(&c.name))
    } else {
        format!("Agents see its tools as {}__tool. A new name applies to sessions started afterwards.", connector_slug(&c.name))
    };

    if c.tools.is_empty() {
        let why = match c.status.as_str() {
            "needs_sign_in" => "Sign in to see what it offers.",
            "error" => "It could not be reached.",
            "ok" => "It offers none.",
            _ => "Asking it what it offers…",
        };
        main = main.child(t.group_title("Tools")).child(t.group(vec![form_row(t, "No tools yet", Some(why.into()), el())], 0.0));
    } else {
        let changed = c.tools.iter().filter(|x| x.policy_override.is_some()).count();
        let summary = if changed > 0 { format!("{} tools · {changed} changed from the default", c.tools.len()) } else { format!("{} tools", c.tools.len()) };
        main = main.child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(t.group_title("Tools"))
                .child(t.faint(summary).truncate().grow(1.0).min_w(0.0))
                .child(row().w(if mac { 180.0 } else { 200.0 }).shrink().min_w(110.0).child(filter_field(t, "tool-filter", &s.tool_filter, "Filter tools", |s| &mut s.tool_filter))),
        );
        let (kind_w, pol_w) = if l.two { (100.0, 170.0) } else { (76.0, 132.0) };
        let head_cell = |s: &str, w: Option<f32>| {
            let e = text(s.to_string()).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2);
            match w {
                Some(w) => row().w(w).child(e),
                None => row().grow(1.0).min_w(0.0).child(e),
            }
        };
        // Every tool, always: nothing to open first.
        let mut table = col()
            .key(format!("tools-{}", c.connector_id))
            .w_full()
            .radius(t.box_radius)
            .fill(t.boxed)
            .clip_rounded(t.box_radius)
            .child(row().w_full().px(pad).py(if mac { 6.0 } else { 8.0 }).border_sides([0.0, 0.0, 0.5, 0.0], t.sep).child(head_cell("Tool", None)).child(head_cell("Kind", Some(kind_w))).child(head_cell("Policy", Some(pol_w))));
        if mac {
            table = table.border(0.5, t.sep);
        }
        let mut n = 0;
        for tool in c.tools.iter().filter(|x| passes(&s.tool_filter, &x.name)) {
            let key = format!("pol-{}-{}", c.connector_id, tool.name);
            let (k2, cid, name, p) = (key.clone(), c.connector_id.clone(), tool.name.clone(), tool.policy);
            let mut pol = row()
                .key(key)
                .h(if mac { 20.0 } else { 28.0 })
                .pl(8.0)
                .pr(6.0)
                .gap(6.0)
                .center_y()
                .radius(t.btn_radius)
                .fill(t.control)
                .role("combobox")
                .label(format!("{} policy: {}", tool.name, policy_short(tool.policy)))
                .child(text(policy_short(tool.policy)).font(TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0)).color(t.text))
                .child(icon(&ic::CHEVRON_DOWN, 9.0).color(t.text2));
            if s.admin {
                pol = pol.focusable(true).hover(Color::WHITE.alpha(0.06)).on_press_tx(move |s: &mut App, tx: &mut Tx| pick_policy(s, tx, k2.clone(), cid.clone(), name.clone(), p, true));
            } else {
                pol = pol.disabled(true).opacity(0.55);
            }
            let mut cell = row().w(pol_w).gap(8.0).center_y().child(pol);
            if tool.policy_override.is_some() {
                cell = cell.child(row().gap(4.0).center_y().child(t.dot(t.accent, 6.0)).child(text("changed").font(TextStyle::new(if mac { 10.5 } else { 12.0 }, 400.0)).color(t.accent_text)));
            }
            let mut r = row()
                .key(format!("tool-{}", tool.name))
                .w_full()
                .h(if mac { 30.0 } else { 40.0 })
                .px(pad)
                .center_y()
                .help(tool.description.clone().unwrap_or_default())
                .child(row().grow(1.0).min_w(0.0).pr(8.0).child(text(tool.name.clone()).font(TextStyle::new(t.fs_mono, 400.0).mono()).color(t.text).truncate()))
                .child(row().w(kind_w).child(t.small(if tool.kind == ToolKind::Read { "Reads" } else { "Changes" }).font(t.font())))
                .child(cell);
            if n % 2 == 1 {
                r = r.fill(Color::WHITE.alpha(0.03));
            }
            n += 1;
            table = table.child(r);
        }
        if n == 0 {
            table = table.child(row().w_full().px(pad).py(10.0).child(t.small("No tools match.")));
        }
        main = main.child(table);
    }

    // Its account, in a word.
    let (word, ink) = match c.status.as_str() {
        _ if signing.is_some() => ("Waiting for the browser…", t.warn),
        "ok" if c.auth == ConnectorAuth::None => ("No sign-in needed", t.ok),
        "ok" => ("Signed in", t.ok),
        "needs_sign_in" => ("Sign-in needed", t.warn),
        "error" => ("Error", t.danger),
        _ => ("Checking…", t.text3),
    };
    let account = row().w_full().gap(8.0).px(pad).py(if mac { 9.0 } else { 12.0 }).center_y().child(t.dot(ink, 7.0)).child(t.label(word).grow(1.0).min_w(0.0)).child(t.small(format!("{} tools", c.tools.len())));
    let default_row = |label: &str, which: &'static str, p: ToolPolicy| {
        let key = format!("pol-{}-{which}", c.connector_id);
        let (k2, cid) = (key.clone(), c.connector_id.clone());
        let picker = if s.admin {
            popup_button(t, key, policy_name(p)).on_press_tx(move |s: &mut App, tx: &mut Tx| pick_policy(s, tx, k2.clone(), cid.clone(), which.into(), p, false))
        } else {
            popup_button(t, key, policy_name(p)).disabled(true).opacity(0.55)
        };
        form_row(t, label, None, picker)
    };
    let mut side = col()
        .w_full()
        .gap(gap)
        .child(t.group_title("Account"))
        .child(t.group(vec![account], 0.0))
        .child(el().h(10.0))
        .child(t.group_title(if mac { "By default" } else { "By Default" }))
        .child(t.group(vec![default_row("Tools that read", "read", c.read_policy), default_row("Tools that change things", "write", c.write_policy)], pad));
    // The same ticks as each workspace's own Connectors list, from this side.
    let mut places = vec![];
    for w in &s.workspaces {
        let on = w.connectors.contains(&c.connector_id);
        let (idw, cid) = (w.workspace_id.clone(), c.connector_id.clone());
        let current = w.connectors.clone();
        let name = ws_name(w).to_string();
        let box_el = if s.admin {
            t.checkbox(on, &name, move |s: &mut App| {
                let mut list = current.clone();
                list.retain(|x| *x != cid);
                if !on {
                    list.push(cid.clone());
                }
                s.act("Change connectors", m::WORKSPACE_UPDATE, json!({"workspace_id": idw, "connectors": list}), Refresh::Workspaces);
            })
        } else {
            t.checkbox_dimmed(on, &name)
        };
        places.push(check_row(t, box_el.key(format!("{}-in-{}", c.connector_id, w.workspace_id)), name, String::new()));
    }
    if !places.is_empty() {
        side = side.child(el().h(10.0)).child(t.group_title("Workspaces")).child(plain_group(t, places));
    }
    side = side.child(footnote(t, &slug));
    if !s.admin {
        side = side.child(local_only(t, "Connector settings"));
    }
    (title, actions, two_col(t, l, main, side))
}

// ---------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------

fn devices(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let mut rows = vec![];
    for d in &s.devices {
        let id = d.device_id.clone();
        let renaming = s.renaming.as_deref() == Some(d.device_id.as_str());
        let seen = d.last_seen_at.map(|ts| {
            let a = short_age(ts, s.look);
            if a == "now" { "Online now".to_string() } else { format!("Last seen {a} ago") }
        });
        let name: El = if renaming {
            let idn = id.clone();
            row().w(260.0).child(t.field_submit(&s.rename, "Name", |s| &mut s.rename, move |s: &mut App, _: &mut Tx| {
                let n = s.rename.text.trim().to_string();
                if !n.is_empty() {
                    s.act("Rename device", m::DEVICE_RENAME, json!({"device_id": idn, "name": n}), Refresh::Devices);
                }
                s.renaming = None;
            }))
        } else {
            col().gap(1.0).child(t.label(d.name.clone())).child(t.small(seen.unwrap_or_else(|| "Never seen".into())))
        };
        let (idr, idv, nm) = (id.clone(), id.clone(), d.name.clone());
        let mut r = row()
            .key(format!("dev-{}", d.device_id))
            .w_full()
            .gap(10.0)
            .px(12.0)
            .py(10.0)
            .center_y()
            .child(icon(&ic::PHONE, 22.0).color(t.text2))
            .child(name)
            .child(el().grow(1.0));
        if s.admin {
            r = r
                .child(t.icon_act(&ic::PENCIL, "Rename…", move |s| {
                    s.renaming = Some(idr.clone());
                    s.rename = rune::TextEdit::new(nm.clone());
                    s.rename.focused = true;
                }))
                .child(t.icon_act_danger(&ic::TRASH, "Revoke this device…", move |s| s.act("Revoke device", m::DEVICE_REVOKE, json!({"device_id": idv}), Refresh::Devices)).key(format!("revoke-{}", d.device_id)));
        }
        rows.push(r);
    }
    if rows.is_empty() {
        rows.push(form_row(t, "No paired devices", Some("Pair your iPhone to start sessions and answer approvals from it.".into()), el()));
    }
    let pair_button = if s.admin {
        t.small_button("Pair iPhone…", |s| s.call(Tag::PairStart, m::DEVICE_PAIR_START, json!({})))
    } else {
        t.small_button_dimmed("Pair iPhone…")
    };
    let pair = row().w_full().pt(6.0).child(el().grow(1.0)).child(pair_button.key("pair"));
    let r = s.info.as_ref().map(|i| i.relay.clone()).unwrap_or_default();
    let relay = vec![
        form_row(
            t,
            "Status",
            r.error.clone(),
            if !r.configured {
                t.small("Off")
            } else {
                t.status(if r.connected { t.ok } else { t.warn }, if r.connected { "Connected" } else { "Disconnected" }, false)
            },
        ),
        form_row(t, "Address", None, t.mono(r.url.clone().unwrap_or_else(|| "Not configured".into())).font(TextStyle::new(t.fs_mono, 400.0).mono()).color(t.text2)),
    ];
    let here = if cfg!(target_os = "macos") && mac { "this Mac" } else { "this computer" };
    let mut c = col()
        .key("devices")
        .w_full()
        .gap(18.0)
        .child(col().w_full().gap(0.0).child(section(t, if mac { "Paired devices" } else { "Paired Devices" }, Some(format!("Phones reach {here} through your relay")), t.group(rows, 44.0))).child(pair));
    if !s.admin {
        c = c.child(local_only(t, "Pairing, renaming and revoking"));
    }
    c.child(section(t, "Relay", None, t.group(relay, if mac { 12.0 } else { 0.0 })))
        .child(screen_sharing(s, t))
}

/// Whether paired phones may see this computer's screen (through screen-relay),
/// and click and type on it. Only this app can turn it on.
fn screen_sharing(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let title = if mac { "Screen sharing" } else { "Screen Sharing" };
    let Some(st) = &s.screen_share else {
        return section(t, title, None, t.group(vec![form_row(t, "Not available", Some("Update agenthostd to share this screen with your phone.".into()), el())], 0.0));
    };
    let p = st.policy;
    let see_switch = if s.admin {
        t.switch(p.enabled, "Let phones see this screen", move |s: &mut App| {
            s.call(Tag::Screen, m::SCREEN_SET_POLICY, json!({"enabled": !p.enabled, "allow_control": p.allow_control && !p.enabled}))
        })
    } else {
        t.switch_dimmed(p.enabled, "Let phones see this screen")
    };
    let control_switch = if s.admin && p.enabled {
        t.switch(p.allow_control, "Let phones click and type", move |s: &mut App| {
            s.call(Tag::Screen, m::SCREEN_SET_POLICY, json!({"enabled": true, "allow_control": !p.allow_control}))
        })
    } else if !s.admin && p.enabled {
        t.switch_dimmed(p.allow_control, "Let phones click and type")
    } else {
        t.small("Off")
    };
    let mut rows = vec![
        form_row(
            t,
            "Let phones see this screen",
            Some("For a sign-in page or an approval in a browser while you're away".into()),
            see_switch,
        ),
        form_row(
            t,
            "Let phones click and type",
            Some(if p.enabled { "Full control of everything you're logged in to".into() } else { "Turn on screen sharing first".into() }),
            control_switch,
        ),
    ];
    if !s.admin {
        rows.push(form_row(t, "Screen sharing policy", None, t.small("Set on the host's own computer")));
    }
    for mode in &st.modes {
        let name = match mode.mode {
            ScreenMode::Desktop => "Your desktop",
            ScreenMode::Browser => "Browser on this computer",
        };
        rows.push(form_row(t, name, Some(mode.detail.clone()), t.status(if mode.available { t.ok } else { t.warn }, if mode.available { "Available" } else { "Unavailable" }, false)));
    }
    if let Some(r) = &st.running {
        let what = if r.control { "Controlled" } else { "Watched" };
        let mut who = if r.viewers > 0 { format!("{what} by {}", r.started_by) } else { format!("Started by {}, waiting for the phone", r.started_by) };
        if let Some(o) = &r.output {
            who.push_str(&format!(" · {o}"));
        }
        rows.push(form_row(t, "Sharing now", Some(who), t.icon_act_danger(&ic::STOP, "Stop sharing the screen", |s| s.call(Tag::Screen, m::SCREEN_STOP, json!({}))).key("screen-stop")));
    }
    if let Some(e) = &st.error {
        rows.push(form_row(t, "Last error", Some(e.clone()), el()));
    }
    section(t, title, Some("Through screen-relay, started only while a phone watches".into()), t.group(rows, if mac { 12.0 } else { 0.0 }))
}

fn qr(payload: &str, t: &Theme) -> El {
    let Ok(code) = qrcode::QrCode::new(payload.as_bytes()) else { return t.mono(payload.to_string()) };
    let w = code.width();
    let colors = code.to_colors();
    let module = (150.0 / w as f32).floor().max(2.0);
    let mut grid = col().key("qr");
    for y in 0..w {
        let mut r = row();
        for x in 0..w {
            let dark = colors[y * w + x] == qrcode::Color::Dark;
            r = r.child(el().size(module, module).fill(if dark { Color::BLACK } else { Color::WHITE }));
        }
        grid = grid.child(r);
    }
    col().padding(14.0).radius(12.0).fill(Color::WHITE).child(grid)
}

fn pairing_sheet(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let Some(p) = &s.pairing else { return el() };
    let mut c = col().w_full().items_center().gap(12.0);
    let title = text("Pair an iPhone").font(TextStyle::new(15.0, MEDIUM)).color(t.text);
    let center = |msg: &str| text(msg.to_string()).font(TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0).lh(if mac { 18.0 } else { 21.0 })).color(t.text2).wrap_anywhere().align(rune::Align::Center).max_w(330.0);
    let buttons;
    match (&p.pending, &p.done) {
        (_, Some(done)) => {
            c = c.child(title).child(t.label(done.clone()));
            buttons = row().w_full().gap(8.0).child(el().grow(1.0)).child(t.button("Done", Btn::Primary, None, |s| s.pairing = None).default_button());
        }
        (pend, None) => {
            c = c.child(title).child(center("In AgentOS on your iPhone, tap Pair and scan this code. It works once and expires in 2 minutes.")).child(qr(&p.qr, t));
            match pend {
                Some(pend) => {
                    let mut code = col()
                        .key("confirm")
                        .w_full()
                        .gap(6.0)
                        .items_center()
                        .padding(14.0)
                        .radius(t.box_radius)
                        .fill(Color::WHITE.alpha(0.05))
                        .child(center(&format!("\u{201c}{}\u{201d} wants to pair. Check it shows the same code:", pend.device_name)))
                        .child(text(pend.short_code.clone()).font(TextStyle::new(26.0, MEDIUM).mono().tracking(2.0)).color(t.text).key("short-code"));
                    if mac {
                        code = code.border(0.5, Color::WHITE.alpha(0.14));
                    }
                    c = c.child(code);
                    buttons = row()
                        .w_full()
                        .gap(8.0)
                        .child(el().grow(1.0))
                        .child(t.button("Refuse", Btn::Default, None, |s| s.confirm_pairing(false)).key("refuse"))
                        .child(
                            t.button("Codes Match, Pair", Btn::Primary, Some(if mac { "↩" } else { "Enter" }), |s| s.confirm_pairing(true))
                                .key("codes-match")
                                .default_button(),
                        );
                }
                None => {
                    c = c.child(t.faint("Waiting for your iPhone…"));
                    buttons = row().w_full().gap(8.0).child(el().grow(1.0)).child(t.button("Cancel", Btn::Default, None, |s| s.pairing = None).key("cancel-pair"));
                }
            }
        }
    }
    let mut sheet = col()
        .key("pairing")
        .w(420.0)
        .gap(18.0)
        .px(24.0)
        .pt(24.0)
        .pb(20.0)
        .fill(t.float_fill)
        .backdrop_blur(30.0)
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.35)).shadow(24.0, 64.0, Color::BLACK.alpha(0.55)).box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .modal(true, |s: &mut App| s.pairing = None)
        .child(c)
        .child(buttons);
    sheet = if mac { sheet.corners([0.0, 0.0, t.dialog_radius, t.dialog_radius]).border_sides([0.0, 0.5, 0.5, 0.5], Color::WHITE.alpha(0.14)) } else { sheet.radius(t.dialog_radius).border(1.0, Color::BLACK.alpha(0.6)) };
    sheet
}

// ---------------------------------------------------------------------------
// A workspace's default login
// ---------------------------------------------------------------------------

const NO_DEFAULT: &str = "None — set by the next session";

fn default_login_row(s: &App, w: &Workspace, t: &Theme) -> El {
    let current = s.default_login(&w.workspace_id);
    let agents = s.info.as_ref().map(|i| i.agents.clone()).unwrap_or_default();
    let label = current.as_ref().and_then(|k| agents.iter().find(|a| &login_key(a) == k)).map(|a| a.label()).unwrap_or_else(|| NO_DEFAULT.to_string());
    let key = format!("default-login-{}", w.workspace_id);
    let (k2, ws) = (key.clone(), w.workspace_id.clone());
    let picker = if s.admin {
        popup_button(t, key, &label).on_press_tx(move |s: &mut App, tx: &mut Tx| pick_default_login(s, tx, k2.clone(), ws.clone()))
    } else {
        popup_button(t, key, &label).disabled(true).opacity(0.55)
    };
    form_row(t, "Default agent", Some("New sessions here start with this login".into()), picker)
}

/// The default-login picker: the logins that work, and None. Natively on macOS; elsewhere each
/// press steps to the next.
fn pick_default_login(s: &mut App, tx: &mut Tx, key: String, ws: String) {
    let agents: Vec<AgentStatus> = s.info.as_ref().map(|i| i.agents.iter().filter(|a| a.available).cloned().collect()).unwrap_or_default();
    let current = s.default_login(&ws);
    if rune::popup_menu_supported() {
        let mut menu = rune::PopupMenu::new();
        for a in &agents {
            let k = login_key(a);
            menu = menu.item(rune::PopupItem::new(k.clone(), a.label()).checked(current.as_deref() == Some(k.as_str())));
        }
        menu = menu.separator().item(rune::PopupItem::new("none", NO_DEFAULT).checked(current.is_none()));
        tx.popup_menu(menu, key, move |s: &mut App, picked, _| match picked {
            Some("none") => s.set_default_login(&ws, None),
            Some(k) => s.set_default_login(&ws, Some(k)),
            None => {}
        });
    } else {
        let keys: Vec<Option<String>> = agents.iter().map(|a| Some(login_key(a))).chain([None]).collect();
        let i = keys.iter().position(|k| *k == current).map(|i| (i + 1) % keys.len()).unwrap_or(0);
        s.set_default_login(&ws, keys[i].as_deref());
    }
}

// ---------------------------------------------------------------------------
// Archived
// ---------------------------------------------------------------------------

fn archived(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let q = s.archive_search.text.trim().to_lowercase();
    let mut rows = vec![];
    for x in &s.archived {
        let title = x.title.clone().unwrap_or_else(|| s.login_label(x));
        let ws = s.workspace(&x.workspace_id).map(|w| if w.kind == WorkspaceKind::Scratch { "Quick tasks".to_string() } else { w.name.clone() }).unwrap_or_default();
        let login = s.login_label(x);
        if !q.is_empty() && ![&title, &ws, &login].iter().any(|f| f.to_lowercase().contains(&q)) {
            continue;
        }
        let when = x.archived_at.map(|ts| {
            let a = short_age(ts, s.look);
            if a == "now" { "Archived just now".to_string() } else { format!("Archived {a} ago") }
        });
        let (open, unarchive, resume) = (x.session_id.clone(), x.session_id.clone(), x.session_id.clone());
        let resumable = s.can_resume(x);
        rows.push(
            row()
                .key(format!("archived-{}", x.session_id))
                .w_full()
                .gap(10.0)
                .px(12.0)
                .py(if mac { 8.0 } else { 12.0 })
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(t.label(title).truncate())
                        .child(t.small(format!("{login} · {ws}{}", when.map(|w| format!(" · {w}")).unwrap_or_default())).truncate()),
                )
                .child(t.icon_act(&ic::EYE, "Open it to read", move |s| {
                    s.close_overlays();
                    s.open_session(&open);
                }))
                .children(resumable.then(|| t.icon_act(&ic::PLAY, "Resume", move |s| s.resume_session(&resume)).key(format!("resume-{}", x.session_id)).help("Unarchive it and carry on where it stopped")))
                .child(t.icon_act(&ic::REOPEN, "Unarchive", move |s| s.unarchive(&unarchive)).key(format!("unarchive-{}", x.session_id))),
        );
    }
    if rows.is_empty() {
        let msg = if q.is_empty() { "No archived sessions" } else { "No archived sessions match" };
        rows.push(form_row(t, msg, Some(format!("Archive a session from its menu or with {}.", crate::commands::label(s.look, crate::commands::Cmd::Archive))), el()));
    }
    let search = row().w(if mac { 220.0 } else { 260.0 }).child(t.field(&s.archive_search, "Search archived", |s| &mut s.archive_search));
    col()
        .key("archived")
        .w_full()
        .gap(if mac { 6.0 } else { 10.0 })
        .child(row().w_full().gap(8.0).center_y().child(t.section_title(if mac { "Archived sessions" } else { "Archived Sessions" })).child(el().grow(1.0)).child(search))
        .child(t.group(rows, if mac { 12.0 } else { 0.0 }))
        .child(footnote(t, "Archived sessions keep their transcript; open one to read it, or resume it to carry on where it stopped. They can't be deleted: the event log is append-only."))
}
