//! Session message and section pins UI (sticky pinned bar, inspector `PanelTab::Pinned`,
//! and subtle pin chips for messages and Markdown sections/blocks).

use crate::icons as ic;
use crate::look::{Theme, MEDIUM, PRESS_SCALE};
use crate::model::{App, PanelTab};
use crate::view::clip;
use agenthost_proto::{MessagePin, MessagePinKind};
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use rune_kit::Kit;

/// A small square Pin/Unpin button matching `session::copy_chip`.
pub fn pin_chip(pinned: bool, label: &str, t: &Theme) -> El {
    row()
        .size(24.0, 24.0)
        .center()
        .radius(t.btn_radius)
        .fill(if pinned { t.accent.alpha(0.18) } else { t.window })
        .border(
            if t.mac() { 0.5 } else { 1.0 },
            if pinned { t.accent.alpha(0.45) } else { t.card_border },
        )
        .role("button")
        .label(label.to_string())
        .help(label.to_string())
        .focusable(true)
        .hover(if pinned { t.accent.alpha(0.26) } else { Color::WHITE.alpha(0.08) })
        .press(Color::WHITE.alpha(0.14))
        .child(
            icon(if pinned { &ic::PIN } else { &ic::PIN }, 12.5)
                .color(if pinned { t.accent_text } else { t.text2 }),
        )
}

fn kind_label(kind: MessagePinKind) -> &'static str {
    match kind {
        MessagePinKind::Prompt => "Prompt",
        MessagePinKind::Reply => "Reply",
        MessagePinKind::Section => "Section",
        MessagePinKind::Decision => "Choice",
    }
}

/// Compact sticky bar at the top of the session transcript when the session has
/// one or more pinned messages/sections. Clicking the title jumps straight to
/// that message; clicking the count pill opens the right `Pinned` inspector tab.
pub fn pinned_bar(s: &App, session_id: &str, t: &Theme) -> Option<El> {
    let pins = s.active_session_message_pins(session_id);
    if pins.is_empty() {
        return None;
    }
    let mac = t.mac();
    let total = pins.len();
    let idx = s
        .pin_bar_index
        .get(session_id)
        .copied()
        .unwrap_or(0)
        .min(total.saturating_sub(1));
    let current = pins[idx];
    let jump_sid = session_id.to_string();
    let jump_seq = current.event_seq;
    let jump_btn = row()
        .key("pinned-bar-jump")
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .px(6.0)
        .py(3.0)
        .radius(t.row_radius)
        .role("button")
        .label(format!("Jump to pinned {}: {}", kind_label(current.kind), current.title))
        .help("Jump to this pinned message in the conversation")
        .focusable(true)
        .hover(t.row_hover)
        .press(Color::WHITE.alpha(0.10))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.jump_to_message(&jump_sid, jump_seq, tx);
        })
        .child(icon(&ic::PIN, 12.5).color(t.accent_text))
        .child(
            row()
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(t.accent.alpha(0.14))
                .child(
                    text(kind_label(current.kind))
                        .font(TextStyle::new(10.5, MEDIUM))
                        .color(t.accent_text),
                ),
        )
        .child(
            text(clip(&current.title, 96))
                .font(TextStyle::new(if mac { 12.5 } else { 13.5 }, MEDIUM))
                .color(t.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        );

    let mut controls = row().gap(4.0).center_y();
    if total > 1 {
        let sid_prev = session_id.to_string();
        let sid_next = session_id.to_string();
        let prev_idx = if idx == 0 { total - 1 } else { idx - 1 };
        let next_idx = (idx + 1) % total;
        controls = controls
            .child(
                t.icon_act(&ic::CHEVRON_UP, "Previous pinned message", move |s: &mut App| {
                    s.pin_bar_index.insert(sid_prev.clone(), prev_idx);
                })
                .key("pinned-bar-prev"),
            )
            .child(
                text(format!("{}/{total}", idx + 1))
                    .font(TextStyle::new(11.0, MEDIUM))
                    .color(t.text2),
            )
            .child(
                t.icon_act(&ic::CHEVRON_DOWN, "Next pinned message", move |s: &mut App| {
                    s.pin_bar_index.insert(sid_next.clone(), next_idx);
                })
                .key("pinned-bar-next"),
            );
    }

    let panel_open = s.panel_shown() == Some(PanelTab::Pinned);
    let open_label = if total == 1 {
        "Open Pinned".to_string()
    } else {
        format!("{total} Pinned")
    };
    let toggle_btn = row()
        .key("pinned-bar-open-panel")
        .h(if mac { 22.0 } else { 26.0 })
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(if panel_open {
            t.accent.alpha(0.18)
        } else {
            Color::WHITE.alpha(0.07)
        })
        .role("button")
        .label(open_label.clone())
        .help(if panel_open {
            "Hide Pinned panel"
        } else {
            "Read pinned messages side-by-side"
        })
        .focusable(true)
        .hover(Color::WHITE.alpha(0.12))
        .press_scale(PRESS_SCALE)
        .on_press(move |s: &mut App| {
            if s.panel_shown() == Some(PanelTab::Pinned) {
                s.hide_panel();
            } else {
                s.show_panel(PanelTab::Pinned);
            }
        })
        .child(
            text(open_label)
                .font(TextStyle::new(11.5, MEDIUM))
                .color(if panel_open { t.accent_text } else { t.text2 }),
        );
    controls = controls.child(toggle_btn);

    let bar = row()
        .key("session-pinned-bar")
        .w_full()
        .px(10.0)
        .py(if mac { 5.0 } else { 6.0 })
        .gap(8.0)
        .center_y()
        .radius(t.box_radius)
        .fill(t.card)
        .border(if mac { 0.5 } else { 1.0 }, t.card_border)
        .child(jump_btn)
        .child(controls);

    Some(
        row()
            .w_full()
            .px(28.0)
            .pt(8.0)
            .pb(2.0)
            .justify_center()
            .child(bar.w_full().max_w(t.column)),
    )
}

/// The right inspector's `Pinned` tab: renders every pinned message or section
/// in full rich Markdown so you can read and check off steps side-by-side while
/// continuing the conversation.
pub fn panel_content(s: &App, session_id: &str, t: &Theme, k: &Kit) -> El {
    let mac = t.mac();
    let pins = s.active_session_message_pins(session_id);
    if pins.is_empty() {
        return col()
            .key("pinned-panel-empty")
            .w_full()
            .grow(1.0)
            .padding(20.0)
            .gap(6.0)
            .child(t.strong("No pinned messages"))
            .child(
                t.small("Pin any prompt, reply, or Markdown section to keep steps and references visible while you chat.")
                    .wrap_anywhere(),
            );
    }

    let mut list = col().key("pinned-panel-list").w_full().gap(12.0).px(14.0).py(12.0);
    let md_width = crate::session::text_width("pinned-panel-list").map(|w| (w - 28.0).max(160.0));
    for pin in pins {
        list = list.child(pin_card(s, session_id, pin, md_width, t, k));
    }

    let header = row()
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, if mac { 0.5 } else { 1.0 }, 0.0], t.sep)
        .child(icon(&ic::PIN, 13.0).color(t.accent_text))
        .child(
            text(format!(
                "{} pinned item{}",
                s.active_session_message_pins(session_id).len(),
                if s.active_session_message_pins(session_id).len() == 1 { "" } else { "s" }
            ))
            .font(TextStyle::new(t.fs_small, MEDIUM))
            .color(t.text2),
        );

    col()
        .key("pinned-pane")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(header)
        .child(
            col()
                .key("pinned-panel-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(list),
        )
}

fn pin_card(
    s: &App,
    session_id: &str,
    pin: &MessagePin,
    md_width: Option<f32>,
    t: &Theme,
    k: &Kit,
) -> El {
    let mac = t.mac();
    let renaming = s
        .pin_renaming
        .as_ref()
        .filter(|(id, _)| id == &pin.pin_id)
        .map(|(_, edit)| edit);

    let title_el = if let Some(edit) = renaming {
        let pid_submit = pin.pin_id.clone();
        let sid_submit = session_id.to_string();
        let input = rune::text_input(edit, TextStyle::new(t.fs, MEDIUM).lh((t.fs * 1.3).round()))
            .single_line()
            .key(format!("pin-rename-input-{}", pin.pin_id))
            .label("Pin title")
            .grow(1.0)
            .min_w(0.0)
            .color(t.text)
            .caret(t.text, t.accent.alpha(0.35))
            .on_edit(|s: &mut App| &mut s.pin_renaming.as_mut().unwrap().1)
            .on_submit(move |s: &mut App, _: &mut Tx| s.commit_rename_message_pin(&sid_submit, &pid_submit))
            .on_input_key(|s: &mut App, ev: &rune::KeyEvent, _: &mut Tx| {
                if ev.key == rune::Key::Escape {
                    s.pin_renaming = None;
                    return true;
                }
                false
            });
        row()
            .grow(1.0)
            .min_w(0.0)
            .h(if mac { 24.0 } else { 28.0 })
            .px(6.0)
            .center_y()
            .radius(t.btn_radius)
            .fill(t.field)
            .border(if mac { 0.5 } else { 1.0 }, t.accent.alpha(0.55))
            .child(input)
    } else {
        text(pin.title.clone())
            .font(TextStyle::new(t.fs, MEDIUM))
            .color(t.text)
            .grow(1.0)
            .min_w(0.0)
            .wrap_anywhere()
    };

    let sid_jump = session_id.to_string();
    let seq_jump = pin.event_seq;
    let copy_src = pin.excerpt.clone();
    let pid_rename = pin.pin_id.clone();
    let title_rename = pin.title.clone();
    let sid_remove = session_id.to_string();
    let pid_remove = pin.pin_id.clone();

    let mut head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            row()
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(t.accent.alpha(0.14))
                .child(
                    text(kind_label(pin.kind))
                        .font(TextStyle::new(10.5, MEDIUM))
                        .color(t.accent_text),
                ),
        )
        .child(title_el)
        .child(
            t.icon_action(&ic::JUMP, "Jump to message", move |s: &mut App, tx: &mut Tx| {
                s.jump_to_message(&sid_jump, seq_jump, tx);
            })
            .key(format!("pin-jump-{}", pin.pin_id)),
        )
        .child(
            t.icon_action(&ic::COPY, "Copy pinned text", move |s: &mut App, tx: &mut Tx| {
                tx.copy(copy_src.clone());
                s.notice = Some("Copied pinned message".into());
            })
            .key(format!("pin-copy-{}", pin.pin_id)),
        )
        .child(
            t.icon_act(&ic::PENCIL, "Rename pin", move |s: &mut App| {
                let mut ed = rune::TextEdit::new(&title_rename);
                ed.focused = true;
                s.pin_renaming = Some((pid_rename.clone(), ed));
            })
            .key(format!("pin-rename-{}", pin.pin_id)),
        )
        .child(
            t.icon_act(&ic::UNPIN, "Unpin", move |s: &mut App| {
                s.remove_message_pin(&sid_remove, &pid_remove);
            })
            .key(format!("pin-remove-{}", pin.pin_id)),
        );
    if renaming.is_some() {
        let pid_save = pin.pin_id.clone();
        let sid_save = session_id.to_string();
        head = head.child(
            t.small_button("Save", move |s: &mut App| {
                s.commit_rename_message_pin(&sid_save, &pid_save);
            })
            .key(format!("pin-rename-save-{}", pin.pin_id)),
        );
    }

    let body = crate::session::reply_in_context(
        s,
        Some(session_id),
        Some(pin.event_seq),
        &pin.excerpt,
        false,
        md_width,
        t,
        k,
    )
    .key(format!("pin-body-{}", pin.pin_id));

    let card = col()
        .key(format!("pin-card-{}", pin.pin_id))
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(t.card_radius)
        .fill(t.card)
        .border(if mac { 0.5 } else { 1.0 }, t.card_border)
        .child(head)
        .child(el().w_full().h(1.0).fill(t.sep))
        .child(body);
    t.elevate(card, 1)
}
