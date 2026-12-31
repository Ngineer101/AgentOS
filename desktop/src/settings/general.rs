//! General settings page: host connection, host status, updates, and voice input.

use crate::bridge::Tag;
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::{update_phase_label, App, Conn};
use agenthost_proto::methods as m;
use agenthost_proto::{UpdatePhase, PROTOCOL_VERSION};
use rune::{col, el, icon, row, text, El, TextStyle};
use serde_json::json;

use super::{form_row, section};

pub(super) fn general(s: &App, t: &Theme) -> El {
    let mut c = col().key("general").w_full().gap(18.0);
    c = c.child(connection(s, t));
    c = c.child(versions_and_updates(s, t));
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
        form_row(t, "Address", None, t.mono(r.url.clone().unwrap_or_else(|| "Not configured: set a relay under Devices or run agenthost relay setup".into())).font(TextStyle::new(t.fs_mono, 400.0).mono()).color(t.text2)),
    ];
    let relay_note = if s.link_remote {
        "This app is paired with the host through it"
    } else {
        "How your phone reaches this computer"
    };
    c.child(section(t, "Relay", Some(relay_note.into()), t.group(relay, if t.mac() { 12.0 } else { 0.0 })))
}

/// Versions of every component (this desktop app, the connected host daemon,
/// CLI, sandbox-runtime, adapters, and installed agents) plus signed release
/// update controls. Visible both on local full installs and paired remote laptops.
fn versions_and_updates(s: &App, t: &Theme) -> El {
    let mut rows = vec![];

    // 1. This desktop app.
    let du = &s.desktop_update;
    let d_label = if crate::updater::IS_RELEASE {
        format!("v{} · protocol {}", du.current_version, PROTOCOL_VERSION)
    } else {
        format!("v{} (dev) · protocol {}", du.current_version, PROTOCOL_VERSION)
    };
    let d_sub = if du.phase.is_busy() {
        Some(update_phase_label(du.phase, du.progress.as_ref()))
    } else if let Some(err) = &du.error {
        Some(err.clone())
    } else if du.update_available {
        du.latest_version
            .as_deref()
            .map(|v| format!("Update v{v} available"))
    } else if !du.can_update {
        du.cannot_update_reason.clone()
    } else {
        du.latest_version.as_deref().map(|_| "Up to date".into())
    };
    let d_trailing = if du.phase.is_busy() {
        t.small(update_phase_label(du.phase, du.progress.as_ref()))
    } else if s.desktop_update_available() {
        row()
            .gap(8.0)
            .center_y()
            .child(t.mono(d_label))
            .child(
                t.small_button("Update", |s: &mut App| s.apply_desktop_update_only())
                    .key("settings-update-desktop"),
            )
    } else {
        t.mono(d_label)
    };
    rows.push(form_row(t, "Desktop app", d_sub, d_trailing));

    // 2. Connected host daemon (local or remote).
    let host_title = if s.link_remote {
        format!(
            "Remote host ({})",
            s.remote_host.as_deref().unwrap_or("paired")
        )
    } else {
        "Host daemon (agenthostd)".into()
    };
    if let Some(info) = &s.info {
        let h_label = format!("v{} · {} · protocol {}", info.version, info.os, info.protocol_version);
        let h_sub = if let Some(hu) = &s.host_update {
            if hu.phase.is_busy() {
                Some(update_phase_label(hu.phase, hu.progress.as_ref()))
            } else if let Some(err) = &hu.error {
                Some(err.clone())
            } else if hu.update_available {
                hu.latest_version
                    .as_deref()
                    .map(|v| format!("Update v{v} available"))
            } else if !hu.can_update {
                hu.cannot_update_reason.clone()
            } else {
                hu.latest_version.as_deref().map(|_| "Up to date".into())
            }
        } else if info.protocol_version < 38 {
            Some("Host is on an older protocol; update once via install.sh to enable in-app updates".into())
        } else {
            None
        };
        let h_trailing = if let Some(hu) = &s.host_update {
            if hu.phase.is_busy() {
                t.small(update_phase_label(hu.phase, hu.progress.as_ref()))
            } else if s.host_update_available() {
                row()
                    .gap(8.0)
                    .center_y()
                    .child(t.mono(h_label))
                    .child(
                        t.small_button("Update Host", |s: &mut App| s.apply_host_update_only())
                            .key("settings-update-host"),
                    )
            } else {
                t.mono(h_label)
            }
        } else {
            t.mono(h_label)
        };
        rows.push(form_row(t, &host_title, h_sub, h_trailing));

        // 3. Host CLI (`agenthost`) version when reported.
        if let Some(cli_ver) = s.host_update.as_ref().and_then(|u| u.cli_version.as_deref()) {
            rows.push(form_row(t, "Host CLI (agenthost)", None, t.mono(format!("v{cli_ver}"))));
        }

        // 4. Sandbox runtime + tools.json revision + installed agent versions.
        if let Some(rt) = &info.sandbox.runtime_version {
            rows.push(form_row(t, "Sandbox runtime", None, t.mono(rt.clone())));
        }
        if let Some(rev) = s.host_update.as_ref().and_then(|u| u.tools_revision) {
            rows.push(form_row(
                t,
                "Adapter manifest (tools.json)",
                None,
                t.mono(format!("revision {rev}")),
            ));
        }
        let mut agent_vers: Vec<String> = vec![];
        for a in &info.agents {
            if a.profile_name.is_none() && a.installed {
                if let Some(v) = &a.version {
                    agent_vers.push(format!("{} {v}", a.display_name));
                }
            }
        }
        if !agent_vers.is_empty() {
            rows.push(form_row(
                t,
                "Installed agents",
                Some(agent_vers.join(" · ")),
                el(),
            ));
        }
    } else {
        rows.push(form_row(t, &host_title, Some("Not connected".into()), t.small("—")));
    }

    // 5. Actions row: Check for Updates + Update All (when both or either ready).
    let latest_text = s
        .desktop_update
        .latest_version
        .as_deref()
        .or_else(|| s.host_update.as_ref().and_then(|u| u.latest_version.as_deref()))
        .map(|v| format!("Latest signed release: v{v}"));
    let mut actions = row().gap(8.0).center_y();
    if s.any_update_available() && !s.update_busy() {
        actions = actions.child(
            t.small_button("Update Now", |s: &mut App| s.click_update())
                .key("settings-update-all"),
        );
    }
    let check_label = if s.desktop_update.phase == UpdatePhase::Checking
        || s.host_update.as_ref().is_some_and(|u| u.phase == UpdatePhase::Checking)
    {
        "Checking…"
    } else {
        "Check for Updates"
    };
    actions = actions.child(
        t.small_button(check_label, |s: &mut App| s.check_for_updates())
            .key("settings-check-updates"),
    );
    rows.push(form_row(t, "Updates", latest_text, actions));

    section(
        t,
        if t.mac() { "Versions & updates" } else { "Versions & Updates" },
        Some("Versions of this desktop app, the connected host, and its components".into()),
        t.group(rows, if t.mac() { 12.0 } else { 0.0 }),
    )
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

pub(super) fn voice_box(s: &App, t: &Theme) -> El {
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
