//! Devices settings page: paired devices, screen sharing, and QR pairing sheet.

use crate::bridge::{Refresh, Tag};
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::App;
use crate::view::short_age;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, TextStyle, Tx};
use serde_json::json;

use super::{form_row, local_only, section};

pub(super) fn devices(s: &App, t: &Theme) -> El {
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
    let address_row = if s.admin && s.relay_editing {
        let editor = row()
            .gap(6.0)
            .center_y()
            .child(row().w(260.0).child(t.field_submit(
                &s.relay_input,
                "wss://agenthost-relay.….workers.dev",
                |s| &mut s.relay_input,
                |s: &mut App, _: &mut Tx| s.save_relay(),
            )))
            .child(t.small_button("Save", |s| s.save_relay()).key("relay-save"))
            .child(t.small_button("Cancel", |s| s.relay_editing = false).key("relay-cancel"));
        form_row(t, "Address", Some("Or run `agenthost relay setup` to deploy to Cloudflare".into()), editor)
    } else {
        let addr_label = t
            .mono(r.url.clone().unwrap_or_else(|| "Not configured".into()))
            .font(TextStyle::new(t.fs_mono, 400.0).mono())
            .color(t.text2);
        let trailing = if s.admin {
            let mut tr = row().gap(8.0).center_y().child(addr_label).child(
                t.small_button(if r.configured { "Change…" } else { "Set…" }, |s| s.start_relay_edit())
                    .key("relay-edit"),
            );
            if r.configured {
                tr = tr.child(t.small_button("Turn Off", |s| s.clear_relay()).key("relay-clear"));
            }
            tr
        } else {
            addr_label
        };
        form_row(t, "Address", None, trailing)
    };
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
        address_row,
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

pub(super) fn pairing_sheet(s: &App, t: &Theme) -> El {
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
