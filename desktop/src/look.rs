//! Two looks from one codebase: macOS (AppKit patterns) and Linux (GNOME / libadwaita), with
//! the design tokens' values. The look follows the OS; `AGENTHOST_DESKTOP_LOOK=macos|gnome`
//! picks one (to render both headlessly on one machine).

use crate::model::App;
use rune::color::hex;
use rune::{col, el, icon, row, text, Color, El, Icon, Shadow, TextStyle, Tx};
use rune_kit::Kit;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Mac,
    Gnome,
}

impl Look {
    /// The look for this run: the env override, else the OS.
    pub fn current() -> Look {
        match std::env::var("AGENTHOST_DESKTOP_LOOK").ok().as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("gnome" | "linux" | "adwaita") => Look::Gnome,
            Some("macos" | "mac") => Look::Mac,
            _ if cfg!(target_os = "macos") => Look::Mac,
            _ => Look::Gnome,
        }
    }
    pub fn mac(self) -> bool {
        self == Look::Mac
    }
}

/// The heaviest weight the app's own labels use: titles, headings, a selected row. Content
/// keeps its bold (Markdown, the terminal). Never bold (600 and up): heavy in Linux's fonts.
/// How far a button sinks while it is pressed.
pub const PRESS_SCALE: f32 = 0.97;
pub const MEDIUM: f32 = 500.0;

fn c(h: &str) -> Color {
    hex(h).unwrap_or(Color::BLACK)
}
fn white(a: f32) -> Color {
    Color::WHITE.alpha(a)
}
fn black(a: f32) -> Color {
    Color::BLACK.alpha(a)
}

/// Colours and sizes for one look.
#[derive(Clone)]
pub struct Theme {
    pub look: Look,
    /// The fill of what floats over the window, a little see-through for the blur behind.
    pub float_fill: Color,
    pub window: Color,
    pub sidebar_top: Color,
    pub sidebar_bottom: Color,
    pub toolbar: Color,
    pub content: Color,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub sep: Color,
    /// The line down the right panel's leading edge. Opaque and lighter than `content`: the
    /// panes on both sides of it can be that colour, and the line is where you drag to resize.
    pub pane_edge: Color,
    pub accent: Color,
    /// Accent as text (links, "Add Folder…").
    pub accent_text: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
    pub bolt: Color,
    /// A merged pull request's mark in the sidebar (an open one's is `ok`, a closed one's `danger`).
    pub pr: Color,
    /// The "your turn" dot by a session: the accent, toned down so a list of them stays quiet.
    pub your_turn: Color,
    /// The dot by a session whose agent finished a turn you haven't looked at yet.
    pub unread: Color,
    /// The user's message bubble: a muted blue, so prompts stand out from the agent's text
    /// when scrolling.
    pub bubble: Color,
    pub control: Color,
    /// A grouped box (Settings forms, sheet lists), or an Adwaita card.
    pub boxed: Color,
    /// Tool call rows and similar cards in the transcript.
    pub card: Color,
    pub card_border: Color,
    pub code_bg: Color,
    pub row_selected: Color,
    pub row_hover: Color,
    pub sheet: Color,
    pub field: Color,
    pub field_border: Color,
    pub focus: Color,
    pub warn_tint: Color,
    pub warn_border: Color,
    // Type.
    pub fs: f32,
    pub fs_small: f32,
    pub fs_mono: f32,
    pub fs_mono_small: f32,
    pub fs_msg: f32,
    // Metrics.
    pub btn_h: f32,
    pub toolbar_h: f32,
    pub sidebar_w: f32,
    pub column: f32,
    // Corner radii: every rounded thing uses one, by what it is, never a number of its own.
    // Only things round by nature are circles or pills (`h / 2`): switches, radio buttons,
    // dots, avatars, the composer's send button, window buttons and status badges.
    /// Every control: buttons, icon buttons (the small hover ones too), one-line fields,
    /// chips you press, tabs.
    pub btn_radius: f32,
    /// A row in a list or a menu.
    pub row_radius: f32,
    /// A box inside a view: grouped settings, menus and popovers, code and detail blocks,
    /// multi-line fields.
    pub box_radius: f32,
    /// A card that stands on its own: approvals, toasts.
    pub card_radius: f32,
    /// Sheets and dialogs.
    pub dialog_radius: f32,
}

impl Theme {
    pub fn new(look: Look) -> Theme {
        match look {
            Look::Mac => Theme {
                look,
                float_fill: c("#2c2c2e").alpha(0.88),
                window: c("#1e1e1e"),
                sidebar_top: c("#3a3842").alpha(0.92),
                sidebar_bottom: c("#2c2a32").alpha(0.92),
                toolbar: c("#2b2b2d"),
                content: c("#1e1e1e"),
                text: white(0.85),
                text2: white(0.55),
                text3: white(0.28),
                sep: white(0.10),
                pane_edge: c("#343434"),
                accent: c("#0a84ff"),
                accent_text: c("#0a84ff"),
                ok: c("#32d74b"),
                warn: c("#ff9f0a"),
                danger: c("#ff453a"),
                bolt: c("#ff9f0a"),
                pr: c("#bf5af2"),
                your_turn: c("#0a84ff").alpha(0.55),
                unread: c("#32d74b"),
                bubble: c("#2c3e60"),
                control: white(0.10),
                boxed: white(0.05),
                card: white(0.04),
                card_border: white(0.10),
                code_bg: black(0.18),
                // The sidebar's selection is grey, so a selected row keeps its status colour.
                row_selected: white(0.10),
                row_hover: white(0.06),
                sheet: c("#2a2a2c"),
                field: black(0.25),
                field_border: white(0.14),
                focus: c("#0a84ff").alpha(0.35),
                warn_tint: c("#ff9f0a").alpha(0.09),
                warn_border: c("#ff9f0a").alpha(0.30),
                fs: 13.0,
                fs_small: 11.0,
                fs_mono: 12.0,
                fs_mono_small: 11.5,
                fs_msg: 13.5,
                btn_h: 24.0,
                btn_radius: 6.0,
                toolbar_h: 52.0,
                sidebar_w: 280.0,
                column: 780.0,
                row_radius: 6.0,
                box_radius: 8.0,
                card_radius: 10.0,
                dialog_radius: 12.0,
            },
            Look::Gnome => Theme {
                look,
                float_fill: c("#36363a").alpha(0.92),
                window: c("#1d1d20"),
                sidebar_top: c("#2e2e32"),
                sidebar_bottom: c("#2e2e32"),
                toolbar: c("#1d1d20"),
                content: c("#1d1d20"),
                text: Color::WHITE,
                text2: white(0.55),
                text3: white(0.40),
                sep: black(0.30),
                pane_edge: c("#36363a"),
                accent: c("#3584e4"),
                accent_text: c("#78aeed"),
                ok: c("#57e389"),
                warn: c("#cd9309"),
                danger: c("#ff7b63"),
                bolt: c("#f8e45c"),
                pr: c("#dc8add"),
                your_turn: c("#3584e4").alpha(0.55),
                unread: c("#57e389"),
                bubble: c("#2c3e60"),
                control: white(0.10),
                boxed: white(0.08),
                card: white(0.08),
                card_border: black(0.10),
                code_bg: black(0.15),
                row_selected: white(0.10),
                row_hover: white(0.05),
                sheet: c("#242428"),
                field: white(0.08),
                field_border: c("#3584e4"),
                focus: c("#3584e4").alpha(0.5),
                warn_tint: white(0.08),
                warn_border: c("#cd9309").alpha(0.6),
                fs: 14.5,
                fs_small: 12.5,
                fs_mono: 13.0,
                fs_mono_small: 12.5,
                fs_msg: 14.5,
                btn_h: 34.0,
                btn_radius: 7.0,
                toolbar_h: 47.0,
                sidebar_w: 300.0,
                column: 800.0,
                row_radius: 7.0,
                box_radius: 12.0,
                card_radius: 12.0,
                dialog_radius: 14.0,
            },
        }
    }

    pub fn mac(&self) -> bool {
        self.look.mac()
    }

    /// rune-kit's tokens recoloured for this look, for the kit pieces the app still uses
    /// (Markdown, text fields).
    pub fn kit(&self) -> Kit {
        let mut k = Kit::neutral(true);
        k.c.text_base = self.text;
        k.c.text_strong = Color::WHITE;
        k.c.text_muted = self.text2;
        k.c.text_faint = self.text3;
        k.c.text_accent = self.accent_text;
        k.c.border_focus = self.accent;
        k.c.bg_base = self.content;
        k.ty.body = TextStyle::new(self.fs_msg, 400.0).lh((self.fs_msg * 1.6).round());
        k.ty.ui = TextStyle::new(self.fs, 400.0).lh((self.fs * 1.45).round());
        k.ty.ui_compact = TextStyle::new(self.fs, 400.0).lh((self.fs * 1.3).round());
        k.ty.mono = TextStyle::new(self.fs_mono, 400.0).mono();
        k
    }

    // ---- type -----------------------------------------------------------------------------

    pub fn font(&self) -> TextStyle {
        TextStyle::new(self.fs, 400.0).lh((self.fs * 1.3).round())
    }
    pub fn font_small(&self) -> TextStyle {
        TextStyle::new(self.fs_small, 400.0).lh((self.fs_small * 1.35).round())
    }
    pub fn font_mono(&self) -> TextStyle {
        TextStyle::new(self.fs_mono, 400.0).mono().lh((self.fs_mono * 1.4).round())
    }

    pub fn label(&self, t: impl Into<String>) -> El {
        text(t.into()).font(self.font()).color(self.text)
    }
    pub fn strong(&self, t: impl Into<String>) -> El {
        text(t.into()).font(TextStyle { weight: MEDIUM, ..self.font() }).color(self.text)
    }
    pub fn small(&self, t: impl Into<String>) -> El {
        text(t.into()).font(self.font_small()).color(self.text2)
    }
    pub fn faint(&self, t: impl Into<String>) -> El {
        text(t.into()).font(self.font_small()).color(self.text3)
    }
    pub fn mono(&self, t: impl Into<String>) -> El {
        text(t.into()).font(self.font_mono()).color(self.text).selectable(true)
    }
    pub fn mono_small(&self, t: impl Into<String>) -> El {
        text(t.into()).font(TextStyle::new(self.fs_mono_small, 400.0).mono().lh((self.fs_mono_small * 1.55).round())).color(self.text2).selectable(true)
    }
    /// A group's heading over a box ("Workspace", "Network").
    pub fn group_title(&self, t: impl Into<String>) -> El {
        if self.mac() {
            text(t.into()).font(TextStyle::new(12.0, MEDIUM)).color(self.text2)
        } else {
            text(t.into()).font(TextStyle::new(15.0, MEDIUM)).color(self.text)
        }
    }
    /// A section's heading in Settings ("Agent logins").
    pub fn section_title(&self, t: impl Into<String>) -> El {
        if self.mac() {
            text(t.into()).font(TextStyle::new(13.0, MEDIUM)).color(self.text)
        } else {
            text(t.into()).font(TextStyle::new(15.0, MEDIUM)).color(self.text)
        }
    }

    // ---- controls -------------------------------------------------------------------------

    /// A push button: `kind` picks the fill, `hint` shows its shortcut inside it.
    pub fn button(&self, t: &str, kind: Btn, hint: Option<&str>, f: impl Fn(&mut App) + 'static) -> El {
        self.button_el(t, kind, hint).on_press(f)
    }
    pub fn button_tx(&self, t: &str, kind: Btn, hint: Option<&str>, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        self.button_el(t, kind, hint).on_press_tx(f)
    }
    fn button_el(&self, t: &str, kind: Btn, hint: Option<&str>) -> El {
        let (fill, ink, hint_ink) = match kind {
            Btn::Default => (self.control, self.text, self.text3),
            Btn::Primary => (self.accent, Color::WHITE, white(0.72)),
            Btn::Destructive if self.mac() => (self.control, self.danger, self.text3),
            Btn::Destructive => (c("#c01c28").alpha(0.35), c("#ff7b63"), self.text2),
            Btn::Flat => (Color::TRANSPARENT, self.accent_text, self.text3),
        };
        // Raised a little: lighter at the top than the bottom, as lit from above.
        let lit = match kind {
            Btn::Default | Btn::Destructive if self.mac() => Some((white(0.13), white(0.09))),
            Btn::Default => Some((white(0.12), white(0.09))),
            Btn::Primary if self.mac() => Some((c("#2491ff"), c("#0a84ff"))),
            Btn::Primary => Some((c("#4a92e8"), c("#3584e4"))),
            Btn::Destructive => Some((c("#cf2e39").alpha(0.45), c("#c01c28").alpha(0.35))),
            Btn::Flat => None,
        };
        let weight = if self.mac() { 400.0 } else { MEDIUM };
        let size = if self.mac() { 13.0 } else { 14.0 };
        let mut b = row()
            .h(self.btn_h)
            .px(if self.mac() { 12.0 } else { 16.0 })
            .gap(8.0)
            .center_y()
            .radius(self.btn_radius)
            .fill(fill)
            .role("button")
            .label(t.to_string())
            .focusable(true)
            .hover(white(0.07))
            .press(white(0.12))
            .press_scale(PRESS_SCALE)
            .child(text(t.to_string()).font(TextStyle::new(size, weight)).color(ink));
        if let Some((top, bottom)) = lit {
            b = b.gradient(top, bottom).shadow(1.0, 2.0, black(0.30)).box_shadow(rune::Shadow { y: 1.0, color: white(if kind == Btn::Primary { 0.22 } else if self.mac() { 0.06 } else { 0.05 }), inset: true, ..Default::default() });
        }
        if let Some(h) = hint {
            b = b.child(text(h.to_string()).font(TextStyle::new(if self.mac() { 11.0 } else { 12.0 }, 400.0)).color(hint_ink)).shortcut_hint(h.to_string());
        }
        b
    }
    /// A small bezel button in a form row ("Show in Finder").
    pub fn small_button(&self, t: &str, f: impl Fn(&mut App) + 'static) -> El {
        self.small_button_el(t, false).on_press(f)
    }
    pub fn small_button_tx(&self, t: &str, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        self.small_button_el(t, false).on_press_tx(f)
    }
    /// A small button for something that can't be undone ("Revoke…").
    pub fn small_button_danger(&self, t: &str, f: impl Fn(&mut App) + 'static) -> El {
        self.small_button_el(t, true).on_press(f)
    }
    fn small_button_el(&self, t: &str, danger: bool) -> El {
        if !self.mac() {
            return self.button_el(t, if danger { Btn::Destructive } else { Btn::Default }, None);
        }
        row()
            .h(22.0)
            .px(10.0)
            .center_y()
            .radius(self.btn_radius)
            .fill(self.control)
            .gradient(white(0.13), white(0.09))
            .shadow(1.0, 2.0, black(0.30))
            .box_shadow(rune::Shadow { y: 1.0, color: white(0.06), inset: true, ..Default::default() })
            .role("button")
            .label(t.to_string())
            .focusable(true)
            .hover(white(0.07))
            .press(white(0.12))
            .press_scale(PRESS_SCALE)
            .child(text(t.to_string()).font(TextStyle::new(12.0, 400.0)).color(if danger { self.danger } else { self.text }))
    }
    /// A borderless icon button (toolbar, composer).
    /// The shadows of something `level` up from the window, as the "Desktop v4" design has
    /// them: 1 a card or a raised button, 2 the composer, a tooltip, a pill, 3 a menu, a
    /// popover, a toast, 4 a sheet, a dialog, the palette. Each is a tight shadow for the
    /// edge and a wide one for the height, as light from above casts.
    pub fn elevate(&self, e: El, level: u8) -> El {
        let top = |a: f32| Shadow { y: 1.0, color: white(a), inset: true, ..Shadow::default() };
        match level {
            0 => e,
            1 => e.shadow(1.0, 2.0, black(0.30)).box_shadow(top(if self.mac() { 0.06 } else { 0.05 })),
            2 => e.shadow(1.0, 2.0, black(0.35)).shadow(6.0, 20.0, black(0.28)).box_shadow(top(0.08)),
            3 => e.shadow(2.0, 6.0, black(0.35)).shadow(12.0, 32.0, black(0.45)).box_shadow(top(0.08)),
            _ => e.shadow(4.0, 12.0, black(0.35)).shadow(24.0, 64.0, black(0.55)).box_shadow(top(0.08)),
        }
    }

    /// Something that floats over the window (a menu, a popover, a sheet, the palette): the
    /// frosted fill, a hairline ring and [`Self::elevate`]'s shadows.
    pub fn floating(&self, e: El, level: u8) -> El {
        let mac = self.mac();
        let e = e.fill(self.float_fill).border(if mac { 0.5 } else { 1.0 }, white(if mac { 0.15 } else { 0.08 })).backdrop_blur(if level >= 4 { 30.0 } else { 24.0 });
        self.elevate(e, level)
    }

    pub fn icon_button(&self, i: &'static Icon, size: f32, label: &str, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        self.icon_button_tinted(i, size, label, if self.mac() { self.text2 } else { self.text }, f)
    }
    /// [`Self::icon_button`] for a command: its tooltip shows the command's keys.
    pub fn icon_button_cmd(&self, i: &'static Icon, size: f32, label: &str, cmd: crate::commands::Cmd, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        self.help_keys(self.icon_button(i, size, label, f), &crate::commands::label(self.look, cmd))
    }
    /// [`Self::icon_button`] with its icon in `ink` (the accent for the main action, red for
    /// one that can't be undone).
    pub fn icon_button_tinted(&self, i: &'static Icon, size: f32, label: &str, ink: Color, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        let side = if self.mac() { 28.0 } else { 34.0 };
        self.icon_el(i, size, side, label, ink).on_press_tx(f)
    }
    /// A smaller icon button for an action inside a row or a card (Edit, Remove, Copy), where
    /// a word in a bezel used to be. Its name is its tooltip and what a screen reader says.
    pub fn icon_action(&self, i: &'static Icon, label: &str, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        self.icon_action_tinted(i, label, self.text2, f)
    }
    pub fn icon_action_tinted(&self, i: &'static Icon, label: &str, ink: Color, f: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        let side = if self.mac() { 24.0 } else { 30.0 };
        self.icon_el(i, if self.mac() { 14.0 } else { 16.0 }, side, label, ink).on_press_tx(f)
    }
    /// [`Self::icon_action`] for a handler that needs no `Tx`, as the word buttons it replaces took.
    pub fn icon_act(&self, i: &'static Icon, label: &str, f: impl Fn(&mut App) + 'static) -> El {
        self.icon_action(i, label, move |s: &mut App, _: &mut Tx| f(s))
    }
    /// [`Self::icon_act`] in red, for what can't be undone.
    pub fn icon_act_danger(&self, i: &'static Icon, label: &str, f: impl Fn(&mut App) + 'static) -> El {
        self.icon_action_tinted(i, label, self.danger, move |s: &mut App, _: &mut Tx| f(s))
    }
    fn icon_el(&self, i: &'static Icon, size: f32, side: f32, label: &str, ink: Color) -> El {
        row()
            .size(side, side)
            .center()
            .radius(self.btn_radius)
            .role("button")
            .label(label.to_string())
            .help(label.to_string())
            .focusable(true)
            .hover(white(0.08))
            .press(white(0.14))
            .press_scale(PRESS_SCALE)
            .child(icon(i, size).color(ink))
    }

    /// `e`'s tooltip with `keys` after its words, as key caps: "Ctrl+Shift+N" is three,
    /// "⌥⌘A" one. Nothing for a command without keys.
    pub fn help_keys(&self, e: El, keys: &str) -> El {
        let caps: Vec<String> = keys.split('+').map(str::trim).filter(|k| !k.is_empty()).map(str::to_string).collect();
        if caps.is_empty() { e } else { e.help_keys(caps) }
    }

    /// How tooltips look and behave, the same on both systems: the name and its keys in a
    /// small dark panel, after a pause the first time and at once on the next button along
    /// or when the keyboard reaches one.
    pub fn help_look(&self) -> rune::HelpLook {
        let mac = self.mac();
        let (pad_x, pad_y) = if mac { (8.0, 4.0) } else { (10.0, 6.0) };
        rune::HelpLook::system(true)
            .fill(if mac { c("#3e3e42").alpha(0.97) } else { c("#141416").alpha(0.94) })
            .ink(self.text)
            .ring(if mac { 0.5 } else { 1.0 }, white(if mac { 0.15 } else { 0.08 }))
            .radius(if mac { 6.0 } else { 8.0 })
            .padding(pad_x, pad_y)
            .font(TextStyle::new(if mac { 12.0 } else { 13.0 }, 400.0))
            .keycaps(white(0.14), self.text2, TextStyle::new(11.0, MEDIUM), false)
            .keycap_shape(16.0, 4.0, 4.0, 3.0, 8.0)
            .delay(0.45)
            .skip_delay(0.3)
            .on_focus(true)
            .fade(0.125, 0.075, 0.97)
            .shadows([Shadow { y: 1.0, blur: 2.0, color: black(0.35), ..Shadow::default() }, Shadow { y: 6.0, blur: 20.0, color: black(0.28), ..Shadow::default() }])
    }

    /// An on/off switch.
    pub fn switch(&self, on: bool, label: &str, f: impl Fn(&mut App) + 'static) -> El {
        let (w, h) = if self.mac() { (32.0, 18.0) } else { (40.0, 22.0) };
        let knob = h - 4.0;
        let track = if on { self.accent } else { white(if self.mac() { 0.12 } else { 0.18 }) };
        row()
            .size(w, h)
            .radius(h / 2.0)
            .fill(track)
            .px(2.0)
            .center_y()
            .role("switch")
            .label(label.to_string())
            .checked(on)
            .focusable(true)
            .on_press(f)
            .child(el().w(if on { w - knob - 4.0 } else { 0.0 }))
            .child(el().size(knob, knob).radius(knob / 2.0).fill(c("#e8e8e8")).shadow(1.0, 2.0, black(0.3)))
    }
    /// A checkbox.
    pub fn checkbox(&self, on: bool, label: &str, f: impl Fn(&mut App) + 'static) -> El {
        let s = if self.mac() { 14.0 } else { 18.0 };
        let mut b = row()
            .size(s, s)
            .center()
            .radius(if self.mac() { 3.5 } else { 5.0 })
            .role("checkbox")
            .label(label.to_string())
            .checked(on)
            .focusable(true)
            .on_press(f);
        b = if on { b.fill(self.accent).child(icon(&crate::icons::CHECK, s - 4.0).color(Color::WHITE)) } else { b.border(1.0, white(0.3)) };
        b
    }
    // ---- controls this connection may not use --------------------------------------------
    // A paired device gets sessions and approvals, never policy: when the app
    // is connected that way, these are the same controls drawn dimmed, with
    // their handlers left off (the host would refuse them anyway).

    /// A push button drawn dimmed and inert; a note by it says where the
    /// action still works.
    pub fn button_dimmed(&self, t: &str, kind: Btn, hint: Option<&str>) -> El {
        self.button_el(t, kind, hint).disabled(true).opacity(0.55)
    }
    /// A small bezel button drawn dimmed and inert (see [`Theme::button_dimmed`]).
    pub fn small_button_dimmed(&self, t: &str) -> El {
        self.small_button_el(t, false).disabled(true).opacity(0.55)
    }
    /// An on/off switch drawn dimmed and inert (see [`Theme::button_dimmed`]).
    pub fn switch_dimmed(&self, on: bool, label: &str) -> El {
        let (w, h) = if self.mac() { (32.0, 18.0) } else { (40.0, 22.0) };
        let knob = h - 4.0;
        let track = if on { self.accent } else { white(if self.mac() { 0.12 } else { 0.18 }) };
        row()
            .size(w, h)
            .radius(h / 2.0)
            .fill(track)
            .px(2.0)
            .center_y()
            .role("switch")
            .label(label.to_string())
            .checked(on)
            .disabled(true)
            .opacity(0.55)
            .child(el().w(if on { w - knob - 4.0 } else { 0.0 }))
            .child(el().size(knob, knob).radius(knob / 2.0).fill(c("#e8e8e8")).shadow(1.0, 2.0, black(0.3)))
    }
    /// A checkbox drawn dimmed and inert (see [`Theme::button_dimmed`]).
    pub fn checkbox_dimmed(&self, on: bool, label: &str) -> El {
        let s = if self.mac() { 14.0 } else { 18.0 };
        let mut b = row()
            .size(s, s)
            .center()
            .radius(if self.mac() { 3.5 } else { 5.0 })
            .role("checkbox")
            .label(label.to_string())
            .checked(on)
            .disabled(true)
            .opacity(0.55);
        b = if on { b.fill(self.accent).child(icon(&crate::icons::CHECK, s - 4.0).color(Color::WHITE)) } else { b.border(1.0, white(0.3)) };
        b
    }
    /// A radio button's circle.
    pub fn radio(&self, on: bool, enabled: bool) -> El {
        let s = if self.mac() { 14.0 } else { 16.0 };
        if on {
            row().size(s, s).radius(s / 2.0).fill(self.accent).center().child(el().size(6.0, 6.0).radius(3.0).fill(Color::WHITE))
        } else {
            el().size(s, s).radius(s / 2.0).border(1.0, white(if enabled { 0.3 } else { 0.15 }))
        }
    }
    /// A grouped box: rows with hairlines between them.
    pub fn group(&self, rows: Vec<El>, inset: f32) -> El {
        let mut b = col().w_full().radius(self.box_radius).fill(self.boxed).clip_rounded(self.box_radius);
        if self.mac() {
            b = b.border(0.5, self.sep);
        }
        let n = rows.len();
        for (i, r) in rows.into_iter().enumerate() {
            b = b.child(r);
            if i + 1 < n {
                b = b.child(self.hairline(inset));
            }
        }
        b
    }
    pub fn hairline(&self, inset: f32) -> El {
        let line = if self.mac() { self.sep } else { black(0.25) };
        row().w_full().pl(inset).child(el().h(if self.mac() { 0.5 } else { 1.0 }).grow(1.0).fill(line))
    }
    /// A coloured status dot.
    pub fn dot(&self, color: Color, size: f32) -> El {
        el().size(size, size).radius(size / 2.0).fill(color)
    }
    /// "● Ready" style status.
    pub fn status(&self, color: Color, t: &str, tinted: bool) -> El {
        row()
            .gap(5.0)
            .center_y()
            .child(self.dot(color, 7.0))
            .child(text(t.to_string()).font(TextStyle::new(if self.mac() { 12.0 } else { 13.0 }, 400.0)).color(if tinted { color } else { self.text2 }))
    }
    /// The "+ −" bar under an AppKit list.
    pub fn plus_minus(&self, add_label: &str, add: impl Fn(&mut App, &mut Tx) + 'static, remove: Option<Box<dyn Fn(&mut App) + 'static>>, note: &str) -> El {
        let cell = |i: &'static Icon, label: &str| {
            row()
                .size(28.0, 26.0)
                .center()
                .border_sides([0.0, 0.5, 0.0, 0.0], self.sep)
                .role("button")
                .label(label.to_string())
                .focusable(true)
                .hover(white(0.06))
                .child(icon(i, 10.0).color(self.text))
        };
        let mut r = row().w_full().h(26.0).center_y().fill(white(0.03)).border_sides([0.5, 0.0, 0.0, 0.0], self.sep).child(cell(&crate::icons::PLUS_SMALL, add_label).on_press_tx(add));
        let minus = cell(&crate::icons::MINUS_SMALL, "Remove");
        r = match remove {
            Some(f) => r.child(minus.on_press(move |s: &mut App| f(s))),
            None => r.child(minus.opacity(0.4).disabled(true)),
        };
        r.child(el().grow(1.0)).child(text(note.to_string()).font(TextStyle::new(11.0, 400.0)).color(self.text3).pr(10.0))
    }
    /// A square letter badge for an agent or connector.
    pub fn badge_letter(&self, letter: char, bg: Color, fg: Color, size: f32) -> El {
        row()
            .size(size, size)
            .center()
            .radius((size * 0.24).round())
            .fill(bg)
            .child(text(letter.to_string()).font(TextStyle::new((size * 0.5).round(), MEDIUM)).color(fg))
    }
    /// A text field, bezelled per look.
    pub fn field(&self, edit: &rune::TextEdit, placeholder: &str, access: fn(&mut App) -> &mut rune::TextEdit) -> El {
        self.field_with(edit, placeholder, access, None)
    }
    /// A text field whose Return does `submit`.
    pub fn field_submit(&self, edit: &rune::TextEdit, placeholder: &str, access: fn(&mut App) -> &mut rune::TextEdit, submit: impl Fn(&mut App, &mut Tx) + 'static) -> El {
        self.field_with(edit, placeholder, access, Some(Box::new(submit)))
    }
    #[allow(clippy::type_complexity)]
    fn field_with(&self, edit: &rune::TextEdit, placeholder: &str, access: fn(&mut App) -> &mut rune::TextEdit, submit: Option<Box<dyn Fn(&mut App, &mut Tx)>>) -> El {
        let style = TextStyle::new(self.fs, 400.0).lh((self.fs * 1.3).round());
        let input = rune::text_input(edit, style)
            .single_line()
            .label(placeholder.to_string())
            .grow(1.0)
            .min_w(0.0)
            .color(self.text)
            .placeholder(placeholder.to_string(), self.text3)
            .caret(self.text, self.accent.alpha(0.35))
            .on_edit(access);
        let input = match submit {
            Some(f) => input.on_submit(move |s: &mut App, tx: &mut Tx| f(s, tx)),
            None => input,
        };
        // A key or password: drawn as dots, never copied out.
        let input = if edit.is_secure() { input.secure() } else { input };
        let h = if self.mac() { 22.0 } else { 34.0 };
        let mut b = row().h(h).w_full().px(if self.mac() { 7.0 } else { 10.0 }).center_y().radius(self.btn_radius).fill(self.field).child(input);
        if self.mac() {
            b = b.border(0.5, self.field_border);
        }
        if edit.focused {
            b = b.box_shadow(rune::Shadow { spread: 3.0, color: self.focus, ..Default::default() });
        }
        b
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Default,
    Primary,
    Destructive,
    Flat,
}

/// An agent's badge: its mark on its colour (Claude orange, Codex white, …), or its letter.
pub fn agent_badge(t: &Theme, agent: agenthost_proto::AgentKind, size: f32, enabled: bool) -> El {
    use agenthost_proto::AgentKind as A;
    let name = agent.display_name();
    let (bg, fg) = match agent {
        A::Claude => (c("#d97757"), Color::WHITE),
        A::Codex => (c("#f2f2f2"), c("#111111")),
        A::Antigravity => (c("#3d5afe"), Color::WHITE),
        A::Opencode => (c("#3a3a3c"), Color::WHITE),
        A::Cursor => (c("#111111"), Color::WHITE),
        A::Fake => (c("#5e5ce6"), Color::WHITE),
    };
    let b = match crate::icons::agent_logo(agent) {
        Some(logo) => row().size(size, size).center().radius((size * 0.24).round()).fill(bg).child(icon(logo, (size * 0.62).round()).color(fg)),
        None => t.badge_letter(name.chars().next().unwrap_or('?').to_ascii_uppercase(), bg, fg, size),
    };
    if enabled {
        b
    } else {
        b.opacity(0.4)
    }
}
