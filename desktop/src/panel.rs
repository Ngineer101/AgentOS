//! The right panel: a trailing pane beside the main one, with a tab per thing it can show.
//! Today that is the terminal, the browser, the open session's changes, files and side questions; a new feature for the
//! panel is a [`PanelTab`], its entry in [`tabs`] and its body in [`pane`].
//!
//! macOS draws it as an inspector (a hairline-separated trailing pane under its own toolbar
//! band); GNOME as the end pane of an AdwOverlaySplitView. In both a line you can see runs
//! down its leading edge: that is where you drag to resize it.

use crate::look::MEDIUM;
use crate::icons as ic;
use crate::look::Theme;
use crate::model::{App, PanelTab, Screen};
use crate::terminal::{PANEL_MAX_W, PANEL_MIN_W};
use rune::{col, el, icon, row, text, Color, El, TextStyle, Tx};
use rune_kit::Kit;

impl PanelTab {
    pub fn title(self) -> &'static str {
        match self {
            PanelTab::Terminal => "Terminal",
            PanelTab::Changes => "Changes",
            PanelTab::Files => "Files",
            PanelTab::Side => "Side Questions",
            PanelTab::Pinned => "Pinned",
            PanelTab::Browser => "Browser",
        }
    }

    fn key(self) -> &'static str {
        match self {
            PanelTab::Terminal => "panel-tab-terminal",
            PanelTab::Changes => "panel-tab-changes",
            PanelTab::Files => "panel-tab-files",
            PanelTab::Side => "panel-tab-side",
            PanelTab::Pinned => "panel-tab-pinned",
            PanelTab::Browser => "panel-tab-browser",
        }
    }

    fn glyph(self) -> &'static rune::Icon {
        match self {
            PanelTab::Terminal => &ic::TERMINAL,
            PanelTab::Changes => &ic::DIFF,
            PanelTab::Files => &ic::FOLDER,
            PanelTab::Side => &ic::BUBBLE,
            PanelTab::Pinned => &ic::PIN,
            PanelTab::Browser => &ic::GLOBE,
        }
    }
}

/// The tabs the panel offers on this screen: the terminal anywhere; in a session, its
/// changes (when it has a branch of its own), its files, and side questions if it has some.
pub fn tabs(s: &App) -> Vec<PanelTab> {
    let mut v = vec![PanelTab::Terminal];
    if s.browser_allowed() {
        v.push(PanelTab::Browser);
    }
    if s.changes_available() {
        v.push(PanelTab::Changes);
    }
    if s.files_available() {
        v.push(PanelTab::Files);
    }
    if matches!(&s.screen, Screen::Session(id) if s.has_side(id)) {
        v.push(PanelTab::Side);
    }
    if matches!(&s.screen, Screen::Session(id) if s.has_message_pins(id)) {
        v.push(PanelTab::Pinned);
    }
    v
}

pub fn pane(s: &App, shown: PanelTab, t: &Theme, k: &Kit) -> El {
    let mac = t.mac();
    // The header band, level with the window's toolbar: the tabs, and a button to hide.
    let mut bar = row().key("panel-tabs").gap(if mac { 2.0 } else { 4.0 }).center_y().role("tablist").focus_group();
    for tab in tabs(s) {
        let count = match tab {
            PanelTab::Changes => s.changed_files().filter(|n| *n > 0),
            PanelTab::Pinned => match &s.screen {
                Screen::Session(id) => {
                    let n = s.active_session_message_pins(id).len();
                    (n > 0).then_some(n)
                }
                _ => None,
            },
            _ => None,
        };
        bar = bar.child(tab_button(t, tab, tab == shown, count));
    }
    let hide = t.icon_button(&ic::CLOSE, 10.0, &format!("Hide {}", shown.title()), |s: &mut App, _: &mut Tx| s.hide_panel()).key("panel-hide");
    let header = if mac {
        row().key("panel-header").w_full().h(t.toolbar_h).pl(10.0).pr(10.0).center_y().fill(t.toolbar).border_sides([0.0, 0.0, 0.5, 0.0], Color::BLACK.alpha(0.6)).window_drag().child(bar).child(el().grow(1.0)).child(hide)
    } else {
        row().key("panel-header").w_full().h(t.toolbar_h).px(6.0).center_y().window_drag().child(bar).child(el().grow(1.0)).child(hide)
    };

    let body = match (shown, &s.screen) {
        (PanelTab::Side, Screen::Session(id)) => crate::side::content(s, id, t, k),
        (PanelTab::Side, _) => col(),
        (PanelTab::Pinned, Screen::Session(id)) => crate::pins::panel_content(s, id, t, k),
        (PanelTab::Pinned, _) => col(),
        (PanelTab::Terminal, _) => crate::terminal::body(s, t),
        (PanelTab::Changes, _) => crate::files::changes(s, t, k),
        (PanelTab::Files, _) => crate::files::files(s, t, k),
        (PanelTab::Browser, _) => crate::browser::body(s, t),
    };
    let mut pane = col()
        .key("panel")
        .w(s.panel_width(t))
        .h_full()
        .min_h(0.0)
        .role("complementary")
        .label(shown.title())
        .child(header)
        .child(body);
    pane = pane.fill(if mac { t.content } else { t.sidebar_top });
    // The line down the leading edge, where the grip is. An element of its own, after the
    // body: a border on the pane is drawn under its children, and a tab's body has a fill.
    let edge = el().key("panel-edge").pin(Some(0.0), Some(0.0), None, Some(0.0)).w(1.0).border_sides([0.0, 0.0, 0.0, if mac { 0.5 } else { 1.0 }], t.pane_edge);
    pane.child(edge).child(grip(s.panel_width(t)))
}

fn tab_button(t: &Theme, tab: PanelTab, on: bool, count: Option<usize>) -> El {
    let mac = t.mac();
    // An icon each, named by its tooltip (with the key that shows it).
    let keys = match tab {
        PanelTab::Terminal => Some(crate::commands::Cmd::ToggleTerminal),
        PanelTab::Browser => Some(crate::commands::Cmd::ToggleBrowser),
        PanelTab::Changes => Some(crate::commands::Cmd::ToggleChanges),
        PanelTab::Files => Some(crate::commands::Cmd::ToggleFiles),
        PanelTab::Side => Some(crate::commands::Cmd::ToggleSide),
        PanelTab::Pinned => Some(crate::commands::Cmd::TogglePinned),
    };
    let side = if mac { 28.0 } else { 34.0 };
    let mut r = row()
        .key(tab.key())
        .h(side)
        .min_w(side)
        .gap(5.0)
        .px(if mac { 7.0 } else { 9.0 })
        .center()
        .radius(t.btn_radius)
        .role("tab")
        .label(tab.title())
        .help(tab.title())
        .checked(on)
        .focusable(true)
        .press_scale(crate::look::PRESS_SCALE)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.show_panel(tab);
            if tab == PanelTab::Terminal {
                tx.focus("term-view", false);
            }
            if tab == PanelTab::Browser {
                tx.focus("browser-view", false);
            }
        })
        .child(icon(tab.glyph(), if mac { 14.0 } else { 16.0 }).color(if on { t.text } else { t.text2 }));
    if let Some(k) = keys {
        r = t.help_keys(r, &crate::commands::label(t.look, k));
    }
    if let Some(n) = count {
        r = r.child(text(n.to_string()).key("count").font(TextStyle::new(t.fs_small, MEDIUM)).color(if on { t.text } else { t.text2 }));
    }
    if on { r.fill(Color::WHITE.alpha(0.12)) } else { r.hover(Color::WHITE.alpha(0.08)).press(Color::WHITE.alpha(0.14)) }
}

/// The panel's leading edge: drag it to make the tab on screen wider or narrower (kept
/// between launches), double-press it for the look's own width.
fn grip(w: f32) -> El {
    const GRIP: f32 = 6.0;
    el().key("panel-grip")
        .role("separator")
        .label("Resize Panel")
        .range_value(f64::from(w), f64::from(PANEL_MIN_W), f64::from(PANEL_MAX_W))
        .range_step(16.0)
        .pin(Some(-GRIP / 2.0), Some(0.0), None, Some(0.0))
        .w(GRIP)
        .cursor(rune::Cursor::ResizeColumn)
        .fill(Color::TRANSPARENT)
        .raise()
        .on_drag(move |s: &mut App, d: &mut rune::Drag, _: &mut Tx| match d.phase {
            rune::Phase::Down if d.clicks == 2 => s.resize_panel(None, true),
            rune::Phase::Down => d.data = w,
            // The edge is the leading one: dragging left widens.
            rune::Phase::Move if d.clicks < 2 => s.resize_panel(Some(d.data - d.dx), false),
            rune::Phase::Up if d.cancelled() && d.clicks < 2 => s.resize_panel(Some(d.data), true),
            rune::Phase::Up if d.clicks < 2 => s.resize_panel(Some(d.data - d.dx), true),
            _ => {}
        })
        .on_step(move |s: &mut App, delta: i32, _: &mut Tx| s.resize_panel(Some(w - delta as f32 * 16.0), true))
}
