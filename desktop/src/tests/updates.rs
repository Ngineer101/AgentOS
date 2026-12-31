//! Navbar update button, hover tooltip, active-session confirmation,
//! sequential host+desktop update flow, and Settings -> General versions UI
//! (tested across both macOS and GNOME looks and local admin / remote paired modes).

use crate::look::Look;
use crate::{bridge, model, updater};
use agenthost_proto::methods as m;
use agenthost_proto::*;

type Ui = rune::Runtime<model::App>;

fn host_status(
    current: &str,
    latest: Option<&str>,
    available: bool,
    active_sessions: u32,
) -> HostUpdateStatus {
    HostUpdateStatus {
        current_version: current.into(),
        latest_version: latest.map(str::to_string),
        update_available: available,
        release_url: latest.map(|v| format!("https://github.com/Ngineer101/AgentOS/releases/tag/v{v}")),
        can_update: true,
        cannot_update_reason: None,
        phase: UpdatePhase::Idle,
        progress: None,
        error: None,
        checked_at: Some(1_700_000_000_000),
        active_sessions,
        active_terminals: 0,
        active_browsers: 0,
        cli_version: Some(current.into()),
        tools_revision: Some(2),
    }
}

fn desktop_status(current: &str, latest: Option<&str>, available: bool) -> updater::DesktopUpdateStatus {
    updater::DesktopUpdateStatus {
        current_version: current.into(),
        latest_version: latest.map(str::to_string),
        update_available: available,
        release_url: latest.map(|v| format!("https://github.com/Ngineer101/AgentOS/releases/tag/v{v}")),
        can_update: true,
        cannot_update_reason: None,
        phase: UpdatePhase::Idle,
        progress: None,
        error: None,
    }
}

fn ui_with(look: Look, admin: bool, link_remote: bool) -> (Ui, tokio::sync::mpsc::UnboundedReceiver<bridge::ToHost>) {
    let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
    let (fake, _from_host, to_host) = bridge::Bridge::fake();
    let base = crate::demo::SCENES.iter().find(|(n, _)| *n == "home").unwrap().1;
    ui.update(move |s, _| {
        base(s);
        s.look = look;
        s.admin = admin;
        s.link_remote = link_remote;
        if link_remote {
            s.remote_host = Some("prod-box".into());
        }
        if let Some(info) = s.info.as_mut() {
            info.version = "0.1.1".into();
            info.protocol_version = PROTOCOL_VERSION;
        }
        s.bridge = Some(fake);
        s.conn = model::Conn::Connected;
    });
    for _ in 0..3 {
        ui.frame(0.016);
    }
    (ui, to_host)
}

fn by_key(ui: &Ui, key: &str) -> Option<rune::ElementInfo> {
    ui.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn click_key(ui: &mut Ui, key: &str) {
    let (x, y) = ui.find(key).unwrap_or_else(|| panic!("no element with key {key}"));
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    for _ in 0..3 {
        ui.frame(0.016);
    }
}

#[test]
fn navbar_update_button_shows_tooltip_and_installs_across_looks_and_modes() {
    for look in [Look::Mac, Look::Gnome] {
        for (admin, link_remote) in [(true, false), (false, true)] {
            let (mut ui, mut to_host) = ui_with(look, admin, link_remote);

            // Hidden when up to date.
            ui.update(|s, _| {
                s.host_update = Some(host_status("0.1.1", Some("0.1.1"), false, 0));
                s.desktop_update = desktop_status("0.1.1", Some("0.1.1"), false);
            });
            ui.frame(0.016);
            assert!(by_key(&ui, "navbar-update-btn").is_none(), "{look:?} admin={admin}");

            // Visible when both desktop & host have an update; tooltip describes both.
            ui.update(|s, _| {
                s.host_update = Some(host_status("0.1.1", Some("0.2.0"), true, 0));
                s.desktop_update = desktop_status("0.1.1", Some("0.2.0"), true);
            });
            ui.frame(0.016);
            let btn = by_key(&ui, "navbar-update-btn").expect("navbar update button");
            let label = btn.label.as_deref().unwrap_or_default();
            assert!(label.contains("v0.2.0"), "{look:?} admin={admin}: {label}");
            if link_remote {
                assert!(label.contains("remote host"), "{label}");
            } else {
                assert!(label.contains("desktop & host"), "{label}");
            }

            // Clicking starts host.update_apply first and queues desktop update for Restarting.
            click_key(&mut ui, "navbar-update-btn");
            let mut saw_host_apply = false;
            while let Ok(cmd) = to_host.try_recv() {
                if let bridge::ToHost::Call { method, .. } = cmd {
                    if method == m::HOST_UPDATE_APPLY {
                        saw_host_apply = true;
                    }
                }
            }
            assert!(saw_host_apply, "{look:?} admin={admin}: expected host.update_apply");

            // When host transitions to Restarting, desktop immediately triggers ApplyDesktopUpdate.
            ui.update(|s, _| {
                let mut restarting = host_status("0.1.1", Some("0.2.0"), true, 0);
                restarting.phase = UpdatePhase::Restarting;
                s.apply(bridge::FromHost::Note(Notification::new(
                    m::N_HOST_UPDATE_CHANGED,
                    serde_json::to_value(restarting).unwrap(),
                )));
            });
            let mut saw_desktop_apply = false;
            while let Ok(cmd) = to_host.try_recv() {
                if matches!(cmd, bridge::ToHost::ApplyDesktopUpdate) {
                    saw_desktop_apply = true;
                }
            }
            assert!(saw_desktop_apply, "{look:?} admin={admin}: expected ApplyDesktopUpdate");
        }
    }
}

#[test]
fn navbar_update_asks_confirmation_when_host_has_active_sessions() {
    for look in [Look::Mac, Look::Gnome] {
        let (mut ui, mut to_host) = ui_with(look, false, true);
        ui.update(|s, _| {
            s.host_update = Some(host_status("0.1.1", Some("0.2.0"), true, 2));
            s.desktop_update = desktop_status("0.2.0", Some("0.2.0"), false);
        });
        ui.frame(0.016);

        click_key(&mut ui, "navbar-update-btn");
        assert!(by_key(&ui, "confirm-update-alert").is_some(), "{look:?}: confirmation dialog");
        assert!(to_host.try_recv().is_err(), "should not apply before confirmation");

        click_key(&mut ui, "confirm-update-go");
        assert!(by_key(&ui, "confirm-update-alert").is_none());
        let mut saw_apply = false;
        while let Ok(cmd) = to_host.try_recv() {
            if matches!(cmd, bridge::ToHost::Call { method, .. } if method == m::HOST_UPDATE_APPLY) {
                saw_apply = true;
            }
        }
        assert!(saw_apply, "{look:?}: expected host.update_apply after confirming");
    }
}

#[test]
fn settings_general_displays_versions_and_update_controls_for_remote_and_local() {
    for look in [Look::Mac, Look::Gnome] {
        for (admin, link_remote) in [(true, false), (false, true)] {
            let (mut ui, mut to_host) = ui_with(look, admin, link_remote);
            ui.update(|s, _| {
                s.host_update = Some(host_status("0.1.1", Some("0.2.0"), true, 0));
                s.desktop_update = desktop_status("0.1.1", Some("0.2.0"), true);
                s.open_settings(model::Tab::General);
            });
            for _ in 0..3 {
                ui.frame(0.016);
            }
            assert!(by_key(&ui, "settings-update-desktop").is_some(), "{look:?} admin={admin}");
            assert!(by_key(&ui, "settings-update-host").is_some(), "{look:?} admin={admin}");
            assert!(by_key(&ui, "settings-update-all").is_some(), "{look:?} admin={admin}");
            assert!(by_key(&ui, "settings-check-updates").is_some(), "{look:?} admin={admin}");

            click_key(&mut ui, "settings-check-updates");
            let mut saw_desktop_check = false;
            let mut saw_host_check = false;
            while let Ok(cmd) = to_host.try_recv() {
                match cmd {
                    bridge::ToHost::CheckDesktopUpdate => saw_desktop_check = true,
                    bridge::ToHost::Call { method, .. } if method == m::HOST_UPDATE_CHECK => {
                        saw_host_check = true;
                    }
                    _ => {}
                }
            }
            assert!(saw_desktop_check, "{look:?} admin={admin}");
            assert!(saw_host_check, "{look:?} admin={admin}");
        }
    }
}
