//! Carrying a session on with another agent (`session.handoff`, protocol 35): the session
//! menu's list of logins, the call it makes, and the line in the conversation where the
//! new agent's answers begin.

use crate::{bridge, model};
use agenthost_proto::methods::SESSION_HANDOFF;
use agenthost_proto::*;

type Ui = rune::Runtime<model::App>;

fn scene(name: &'static str, protocol: Option<u32>) -> (Ui, tokio::sync::mpsc::UnboundedReceiver<bridge::ToHost>) {
    let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
    let (fake, _from_host, to_host) = bridge::Bridge::fake();
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == name).unwrap().1;
    ui.update(move |s, _| {
        f(s);
        if let Some(p) = protocol {
            s.info.as_mut().unwrap().protocol_version = p;
        }
        s.bridge = Some(fake);
        s.conn = model::Conn::Connected;
    });
    for _ in 0..3 {
        ui.frame(0.016);
    }
    (ui, to_host)
}

fn item(ui: &Ui, label: &str) -> Option<rune::ElementInfo> {
    ui.elements().into_iter().find(|e| e.role == "menuitem" && e.label.as_deref() == Some(label))
}

fn click(ui: &mut Ui, label: &str) {
    let b = item(ui, label).unwrap_or_else(|| panic!("no menu item {label}"));
    let (x, y) = (b.rect[0] + b.rect[2] / 2.0, b.rect[1] + b.rect[3] / 2.0);
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    for _ in 0..3 {
        ui.frame(0.016);
    }
}

fn handoffs(to_host: &mut tokio::sync::mpsc::UnboundedReceiver<bridge::ToHost>) -> Vec<serde_json::Value> {
    let mut calls = vec![];
    while let Ok(cmd) = to_host.try_recv() {
        if let bridge::ToHost::Call { method, params, .. } = cmd {
            if method == SESSION_HANDOFF {
                calls.push(params);
            }
        }
    }
    calls
}

/// The session menu offers it on a host that can; the list has every login but the
/// session's own, with the ones that cannot take over greyed and saying why; picking one
/// asks the host for exactly that login.
#[test]
fn the_session_menu_hands_the_session_to_another_login() {
    // An older host has no such item.
    let (mut ui, _to_host) = scene("session-handoff-menu", Some(34));
    ui.update(|s, _| s.menu = Some(model::Menu::Session));
    ui.frame(0.016);
    assert!(item(&ui, "Rename Session…").is_some());
    assert!(item(&ui, "Continue With Another Agent…").is_none());

    // From the session menu to the list of logins.
    let (mut ui, mut to_host) = scene("session-handoff-menu", None);
    ui.update(|s, _| s.menu = Some(model::Menu::Session));
    ui.frame(0.016);
    click(&mut ui, "Continue With Another Agent…");
    ui.update(|s, _| assert_eq!(s.menu, Some(model::Menu::Handoff)));
    // ses_1 runs as Claude Code · Work: that login is not offered, the others are.
    assert!(item(&ui, "Claude Code · Work").is_none());
    for login in ["Claude Code", "Claude Code · Personal", "Codex", "OpenCode", "Antigravity CLI"] {
        assert!(item(&ui, login).is_some(), "{login}");
    }
    // One that is signed out cannot be picked: the press only dismisses the menu, as a
    // press on any greyed item does.
    click(&mut ui, "Antigravity CLI");
    assert!(handoffs(&mut to_host).is_empty());
    ui.update(|s, _| s.menu = Some(model::Menu::Handoff));
    ui.frame(0.016);

    click(&mut ui, "Codex");
    let calls = handoffs(&mut to_host);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["session_id"], "ses_1");
    assert_eq!(calls[0]["agent"], "codex");
    assert_eq!(calls[0]["profile_id"], "codex");
    ui.update(|s, _| assert_eq!(s.menu, None));

    // A profile is named by its id.
    ui.update(|s, _| s.menu = Some(model::Menu::Handoff));
    ui.frame(0.016);
    click(&mut ui, "Claude Code · Personal");
    let calls = handoffs(&mut to_host);
    assert_eq!((calls[0]["agent"].as_str(), calls[0]["profile_id"].as_str()), (Some("claude"), Some("prof_personal")));
}

/// Not while a turn runs (the host would refuse), and not for an archived session.
#[test]
fn a_running_session_cannot_be_handed_over() {
    let (mut ui, mut to_host) = scene("session-handoff-menu", None);
    ui.update(|s, tx| {
        let x = s.sessions.iter_mut().find(|x| x.session_id == "ses_1").unwrap();
        x.state = SessionState::Running;
        let x = x.clone();
        assert!(!s.can_handoff(&x));
        // The command does nothing, from the palette or a key.
        s.menu = None;
        crate::commands::run(s, crate::commands::Cmd::HandoffSession, tx);
        assert_eq!(s.menu, None);
        s.menu = Some(model::Menu::Session);
    });
    ui.frame(0.016);
    // There, and greyed: pressing it opens no list of logins.
    click(&mut ui, "Continue With Another Agent…");
    ui.update(|s, _| assert_eq!(s.menu, None));
    assert!(handoffs(&mut to_host).is_empty());

    ui.update(|s, _| {
        let x = s.sessions.iter_mut().find(|x| x.session_id == "ses_1").unwrap();
        x.state = SessionState::Failed;
        let mut x = x.clone();
        assert!(s.can_handoff(&x), "a failed session is rescued by a handoff");
        x.archived_at = Some(1);
        assert!(!s.can_handoff(&x));
    });
}

/// Where the session changed hands the conversation has a line saying who carries it on.
#[test]
fn the_conversation_shows_where_the_new_agent_took_over() {
    let (ui, _to_host) = scene("session-handoff", None);
    let badge = ui
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("agent-changed-")))
        .expect("the handoff's line");
    assert_eq!(badge.label.as_deref(), Some("Continued with Codex"));
}
