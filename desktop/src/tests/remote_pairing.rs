use super::*;
use crate::bridge;
use crate::commands::{self, Cmd};
use crate::model::{self, Conn, Screen};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Remote access: the app as a paired device
// ---------------------------------------------------------------------------


/// The pairing payload a host's `agenthost device pair` shows, once its relay
/// is up (fetched the way the host's own CLI does).
fn pair_payload(rt: &tokio::runtime::Runtime, socket: &std::path::Path) -> String {
    rt.block_on(async {
        loop {
            let (c, _) = agenthost_client::Client::connect(socket).await.unwrap();
            let info: HostInfo = c.call(m::HOST_INFO, json!({})).await.unwrap();
            if !info.relay.connected {
                drop(c);
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            let r: PairStartResult = c.call(m::DEVICE_PAIR_START, json!({})).await.unwrap();
            return r.qr_payload;
        }
    })
}

/// Accepts a pairing on the host side, as someone at its keyboard would.
fn accept_pairing(rt: &tokio::runtime::Runtime, socket: std::path::PathBuf) {
    rt.spawn(async move {
        let (c, mut notes) = agenthost_client::Client::connect(&socket).await.unwrap();
        while let Some(n) = notes.recv().await {
            if n.method == m::N_PAIRING_PENDING {
                let pid = n.params["pairing_id"].as_str().unwrap().to_string();
                c.request(m::DEVICE_PAIR_CONFIRM, json!({"pairing_id": pid, "accept": true})).await.unwrap();
                break;
            }
        }
    });
}

/// The pair request the form is waiting on.
fn pair_attempt(app: &model::App) -> u64 {
    app.pair_remote.as_ref().map_or(0, |p| p.attempt)
}

/// A paired host's keys, as the pairing handshake hands them over.
fn sample_state() -> agenthost_client::remote::DeviceState {
    agenthost_client::remote::DeviceState {
        relay_url: "wss://relay.example.com".into(),
        relay_id: "relay_x".into(),
        host_key: "aG9zdA==".into(),
        host_name: "workstation".into(),
        device_id: "dev_1".into(),
        host_id: "host_1".into(),
        noise_private: "AAAA".into(),
        relay_private: "AAAA".into(),
    }
}

/// The pairing form's round trip, with no host needed: the code to compare
/// shows while the host decides, the keys are kept on accept, and a laptop
/// with nothing local of its own switches at once — and remembers it.
#[test]
fn remote_pairing_result_switches_a_laptop_with_no_local_host() {
    // The env vars below are the whole process's: no other test may start a
    // bridge (which reads them) meanwhile.
    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir("ahmp");
    // A laptop that has remembered nothing yet: no config folder exists, and
    // the keys are the first thing kept in it.
    let cfg = dir.path().join("cfg");
    let _env = EnvGuard::new(vec![
        ("AGENTHOST_DESKTOP_DIR", cfg.to_string_lossy().into_owned()),
        ("AGENTHOST_REMOTE", cfg.join("remote.json").to_string_lossy().into_owned()),
    ]);
    let mut app = model::init();
    app.conn = Conn::Down("no host here".into());

    // A stray code with no form open is dropped.
    app.apply(bridge::FromHost::PairCode { attempt: 0, code: "314 159".into() });
    assert!(app.pair_remote.is_none());

    app.start_remote_pair();
    assert!(app.pair_remote.as_ref().is_some_and(|p| p.payload.focused), "the form asks for the payload first");
    app.pair_remote.as_mut().unwrap().payload.replace_text("agenthost://pair?…");
    app.send_remote_pair();
    assert!(app.pair_remote.as_ref().is_some_and(|p| p.busy));
    let first = pair_attempt(&app);
    app.apply(bridge::FromHost::PairCode { attempt: first, code: "314 159".into() });
    assert!(app.pair_remote.as_ref().is_some_and(|p| p.code.as_deref() == Some("314 159")));

    // Closing the form gives that request up: a late answer to it keeps no
    // keys and switches nothing, with the form closed or open on a new try.
    app.cancel_remote_pair();
    app.apply(bridge::FromHost::PairResult { attempt: first, result: Ok(sample_state()) });
    assert!(app.remote_host.is_none() && !bridge::remote_state_path().exists(), "a cancelled pairing keeps nothing");
    assert!(matches!(app.conn, Conn::Down(_)) && !crate::prefs::load().prefer_remote);
    app.start_remote_pair();
    app.pair_remote.as_mut().unwrap().payload.replace_text("agenthost://pair?…");
    app.send_remote_pair();
    app.apply(bridge::FromHost::PairCode { attempt: first, code: "271 828".into() });
    app.apply(bridge::FromHost::PairResult { attempt: first, result: Err("too late".into()) });
    assert!(app.pair_remote.as_ref().is_some_and(|p| p.busy && p.code.is_none() && p.error.is_none()), "the new try is not answered by the old one");

    // The host accepts.
    app.apply(bridge::FromHost::PairResult { attempt: pair_attempt(&app), result: Ok(sample_state()) });
    assert!(app.pair_remote.is_none(), "the form closes on success");
    assert_eq!(app.remote_host.as_deref(), Some("workstation"));
    let saved = agenthost_client::remote::DeviceState::load(&bridge::remote_state_path()).unwrap();
    assert_eq!((saved.host_name.as_str(), saved.device_id.as_str()), ("workstation", "dev_1"));
    assert!(app.conn == Conn::Connecting, "a laptop with no host of its own goes there at once");
    assert!(crate::prefs::load().prefer_remote, "and comes back there next launch");
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("Paired with workstation")));

    // The bridge says where it is headed before it gets there, so a paired
    // host that is asleep is still shown as the paired host, read-only.
    app.apply(bridge::FromHost::Link { remote: true, switched: true });
    assert!(app.link_remote && !app.admin);
    app.apply(bridge::FromHost::Disconnected("the host is offline (code 4404)".into()));
    assert!(app.link_remote, "being down does not change which host this is");
    app.apply(bridge::FromHost::Link { remote: false, switched: true });
    assert!(!app.link_remote && app.admin);
}

/// The same result on a computer whose own host is in use: nothing switches,
/// and the next launch is still this computer's.
#[test]
fn remote_pairing_result_leaves_a_live_local_host_alone() {
    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir("ahmq");
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    let _env = EnvGuard::new(vec![
        ("AGENTHOST_DESKTOP_DIR", cfg.to_string_lossy().into_owned()),
        ("AGENTHOST_REMOTE", dir.path().join("remote.json").to_string_lossy().into_owned()),
    ]);
    let mut app = model::init();
    app.conn = Conn::Connected;

    app.start_remote_pair();
    app.pair_remote.as_mut().unwrap().payload.replace_text("agenthost://pair?…");
    app.send_remote_pair();
    app.apply(bridge::FromHost::PairResult { attempt: pair_attempt(&app), result: Ok(sample_state()) });

    // Still on the local host; the keys are kept but nothing is hijacked.
    assert!(app.conn == Conn::Connected);
    assert!(!crate::prefs::load().prefer_remote, "the next launch is not taken over");
    assert!(agenthost_client::remote::DeviceState::load(&bridge::remote_state_path()).is_ok());
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("Settings")), "the notice points at the switch");

    // A refusal instead: the form stays open, says why, and can try again.
    let mut app2 = model::init();
    app2.conn = Conn::Down("no host here".into());
    app2.start_remote_pair();
    app2.pair_remote.as_mut().unwrap().payload.replace_text("agenthost://pair?…");
    app2.send_remote_pair();
    app2.apply(bridge::FromHost::PairResult { attempt: pair_attempt(&app2), result: Err("pairing refused: not today".into()) });
    assert!(app2.pair_remote.as_ref().is_some_and(|p| !p.busy && p.error.as_deref() == Some("pairing refused: not today")));
    assert!(app2.remote_host.is_none(), "no keys were kept for a refused pairing");
}

/// A laptop with no local host pairs with a remote one through the dev relay
/// (paste the code, compare the 6 digits, the host accepts), connects by
/// itself, runs a session over the tunnel, and cannot manage the host: a
/// paired device gets sessions and approvals, never policy. Revoking it there
/// ends the connection for good.
#[test]
fn remote_pairing_connects_runs_and_stays_read_only() {    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir("ahr");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let relay = rt.block_on(agenthost_host::relay_dev::DevRelay::start("127.0.0.1:0")).unwrap();
    let (_host, socket) = start_host(&rt, dir.path(), Some(relay.url()));

    // The app's own files (the paired keys, its preferences) stay in the test
    // dir, and there is no local host: a socket file nothing answers, so the
    // app doesn't start a daemon of its own.
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    let _env = EnvGuard::new(vec![("AGENTHOST_DESKTOP_DIR", cfg.to_string_lossy().into_owned())]);
    let dead = dir.path().join("dead.sock");
    std::fs::write(&dead, b"").unwrap();
    let mut app = model::init();
    app.bridge = Some(bridge::start_with_socket(dead.clone(), Arc::new(|| {}), Default::default()));
    pump(&mut app, |a| matches!(a.conn, Conn::Down(_)));

    let qr = pair_payload(&rt, &socket);
    accept_pairing(&rt, socket.clone());
    app.start_remote_pair();
    assert!(app.pair_remote.as_ref().is_some_and(|p| p.name.text.starts_with("Desktop")), "the form names this app");
    app.pair_remote.as_mut().unwrap().payload.replace_text(&qr);
    app.send_remote_pair();
    pump(&mut app, |a| {
        // The code to compare shows while the host waits; then the keys arrive.
        a.pair_remote.is_none() && a.remote_host.is_some()
    });

    // Nothing local was in use, so the app went there by itself — and will
    // next launch too. (Wait for workspaces and the initial watched session
    // list as well so `session.create` below cannot race `session.list`.)
    pump(&mut app, |a| {
        a.conn == Conn::Connected
            && a.link_remote
            && !a.admin
            && a.info.is_some()
            && !a.workspaces.is_empty()
            && a.seen.is_some()
    });
    assert!(crate::prefs::load().prefer_remote, "a laptop with no host of its own comes back to the paired one");
    let state = agenthost_client::remote::DeviceState::load(&bridge::remote_state_path()).unwrap();
    assert_eq!(state.host_name, app.remote_host.clone().unwrap());

    // A session runs over the tunnel like over the socket.
    let mut tx = rune::Tx::default();
    commands::run(&mut app, Cmd::QuickTask, &mut tx);
    app.new_agent = Some("fake".into());
    app.start_from_sheet();
    pump(&mut app, |a| matches!(&a.screen, Screen::Session(id) if a.session(id).is_some_and(|s| s.state == SessionState::Idle)));
    let Screen::Session(sid) = app.screen.clone() else { unreachable!() };
    app.prompt.replace_text("hello from the laptop");
    app.send_prompt();
    pump(&mut app, |a| {
        a.transcripts.get(&sid).is_some_and(|t| t.events.iter().any(|e| e.kind == EventType::AgentMessage && e.payload["text"] == "echo: hello from the laptop"))
    });

    // Managing the host is refused — by the host, whatever the UI allows.
    app.error = None;
    app.act("Add workspace", m::WORKSPACE_ADD, json!({"path": dir.path().join("nope")}), bridge::Refresh::None);
    pump(&mut app, |a| a.error.as_deref().is_some_and(|e| e.contains("may not call workspace.add")));

    // Revoked on the host: the tunnel says why, and no retry brings it back.
    let device_id = agenthost_client::remote::DeviceState::load(&bridge::remote_state_path()).unwrap().device_id;
    rt.block_on(async {
        let (c, _) = agenthost_client::Client::connect(&socket).await.unwrap();
        c.request(m::DEVICE_REVOKE, json!({"device_id": device_id})).await.unwrap();
    });
    pump(&mut app, |a| matches!(&a.conn, Conn::Down(e) if e.contains("removed")));
    std::thread::sleep(Duration::from_millis(700));
    app.drain();
    assert!(matches!(app.conn, Conn::Down(_)), "a removed device is not retried");
}

/// Paired from a computer whose own host is in use: nothing switches by
/// itself; "Connect to <host>" is the choice, remembered for next launch, and
/// "Use this computer" is the way back.
#[test]
fn pairing_with_a_local_host_leaves_the_switch_to_you() {
    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempdir("ahpr");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let relay = rt.block_on(agenthost_host::relay_dev::DevRelay::start("127.0.0.1:0")).unwrap();
    let (_host, socket) = start_host(&rt, dir.path(), Some(relay.url()));
    let cfg = dir.path().join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    let _env = EnvGuard::new(vec![("AGENTHOST_DESKTOP_DIR", cfg.to_string_lossy().into_owned())]);
    let mut app = connect(&socket);

    let qr = pair_payload(&rt, &socket);
    accept_pairing(&rt, socket.clone());
    app.start_remote_pair();
    app.pair_remote.as_mut().unwrap().payload.replace_text(&qr);
    app.send_remote_pair();
    pump(&mut app, |a| a.pair_remote.is_none() && a.remote_host.is_some());

    // Still on the local host, which keeps its rights: the switch is a choice.
    assert!(app.conn == Conn::Connected && !app.link_remote && app.admin);
    assert!(!crate::prefs::load().prefer_remote, "nothing hijacks the next launch");
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("Settings")), "the notice points at the switch");

    // The choice, once made, is remembered.
    app.connect_remote();
    pump(&mut app, |a| a.conn == Conn::Connected && a.link_remote && !a.admin);
    assert!(crate::prefs::load().prefer_remote);

    // And back again, by choice too.
    app.use_local_host();
    pump(&mut app, |a| a.conn == Conn::Connected && !a.link_remote && a.admin);
    assert!(!crate::prefs::load().prefer_remote);
}

/// The compact sidebar's model: Pinned first (in the order pinned), groups of the newest few
/// with "Show N more", collapsed groups out of the walking order, and search showing all.
#[test]
fn compact_sidebar_pins_collapses_and_shows_more() {
    let mut app = model::init();
    let scene = crate::demo::SCENES.iter().find(|(n, _)| *n == "sidebar").unwrap().1;
    scene(&mut app);
    let ids = |l: Vec<&agenthost_proto::Session>| l.into_iter().map(|x| x.session_id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(app.pinned_sessions()), ["ses_3"]);
    let relay = || app.sidebar_groups().into_iter().find(|(w, _)| w.workspace_id == "ws_relay").map(|(_, l)| l.len()).unwrap();
    assert_eq!(relay(), 12, "the pinned one leaves its group");
    let group = |a: &model::App| {
        let groups = a.sidebar_groups();
        let (_, l) = groups.iter().find(|(w, _)| w.workspace_id == "ws_relay").unwrap();
        let (rows, hidden) = a.group_rows("ws_relay", l);
        (rows.len(), hidden)
    };
    assert_eq!(group(&app), (model::GROUP_SHOWN, 4));
    // Pinned sessions come first in the order and the numbers.
    assert_eq!(app.sidebar_order()[0], "ses_3");
    assert_eq!(app.numbered()[0], "ses_3");
    // A session that's working always shows, however old.
    app.sessions.iter_mut().find(|x| x.session_id == "ses_s11").unwrap().state = SessionState::Running;
    assert_eq!(group(&app), (model::GROUP_SHOWN + 1, 3));
    app.show_all.insert("ws_relay".into());
    assert_eq!(group(&app), (12, 0));
    // Collapsed: no rows, nothing to walk or number; a search shows the matches anyway.
    app.toggle_group("ws_relay");
    assert_eq!(group(&app), (0, 0));
    assert!(!app.sidebar_order().contains(&"ses_1".to_string()));
    app.search.replace_text("oauth");
    assert_eq!(app.sidebar_order(), ["ses_2"]);
    app.search.replace_text("");
    app.toggle_group("ws_relay");
    assert!(app.sidebar_order().contains(&"ses_1".to_string()));
    // Pinning another puts it after the first; unpinning sends it home.
    app.set_pinned("ses_1", true);
    assert_eq!(ids(app.pinned_sessions()), ["ses_3", "ses_1"]);
    app.set_pinned("ses_3", false);
    assert_eq!(ids(app.pinned_sessions()), ["ses_1"]);
    assert!(app.sidebar_groups().iter().any(|(_, l)| l.iter().any(|x| x.session_id == "ses_3")));
    // Escape in the search field clears it, then closes it.
    app.open_search();
    app.search.replace_text("x");
    app.close_search();
    assert!(app.search_open && app.search.text.is_empty());
    app.close_search();
    assert!(!app.search_open);
    // A host before protocol 8 can't pin.
    assert!(app.has_pins());
    app.info.as_mut().unwrap().protocol_version = 7;
    assert!(!app.has_pins());
}

/// In the New Session sheet ⌘1…9 (Ctrl+1…9) start a session in the workspace on that row,
/// as its default login (else the login picked), and each row shows its key. No session is
/// jumped to; with no login to start as, the row is picked and the sheet stays.
#[test]
fn the_sheets_numbers_start_in_its_workspaces() {
    use crate::look::Look;
    use rune::{Key, KeyEvent, Mods};
    let none = Mods::default();
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "new").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let read = |ui: &mut rune::Runtime<model::App>| {
            let r = std::rc::Rc::new(std::cell::RefCell::new((vec![], None, None, false, Screen::Home)));
            let r2 = r.clone();
            ui.update_if(move |s, _| {
                *r2.borrow_mut() = (s.sheet_workspaces().iter().map(|w| w.workspace_id.clone()).collect::<Vec<_>>(), s.new_ws.clone(), s.new_agent.clone(), s.new_open, s.screen.clone());
                false
            });
            let got = r.borrow().clone();
            got
        };
        let (order, _, _, _, screen) = read(&mut ui);
        assert!(order.len() >= 3 && order.len() < 9, "{look:?}: the scene has a few workspaces");
        for n in 1..=order.len() {
            assert!(ui.find(&format!("pick-key-{n}")).is_some(), "{look:?}: row {n} shows its key");
        }
        assert!(ui.find(&format!("pick-key-{}", order.len() + 1)).is_none(), "{look:?}");
        // The Mac look's ⌘ is the logo key on this (Linux) build.
        let press = |ui: &mut rune::Runtime<model::App>, n: usize| {
            let c = char::from_digit(n as u32, 10).unwrap();
            let ev = if look == Look::Mac { KeyEvent { key: Key::Text(c.to_string()), mods: Mods { logo: true, ..none } } } else { KeyEvent { key: Key::Command(c), mods: Mods { cmd: true, ctrl: true, ..none } } };
            ui.key(ev);
            ui.frame(0.016);
            ui.frame(0.016);
        };
        let reopen = |ui: &mut rune::Runtime<model::App>| {
            ui.update(|s, _| s.open_new_session(false));
            ui.frame(0.016);
            ui.frame(0.016);
        };
        for n in [3, 1, 2] {
            // A number past the list does nothing.
            press(&mut ui, 9);
            assert!(read(&mut ui).3, "{look:?}: 9 has no row");
            press(&mut ui, n);
            let (_, ws, login, open, now) = read(&mut ui);
            assert_eq!(ws.as_deref(), Some(order[n - 1].as_str()), "{look:?}: {n} starts in row {n}");
            assert!(login.is_some() && !open, "{look:?}: started, so the sheet closed");
            assert!(ui.find("new-session").is_none(), "{look:?}");
            assert!(now == screen, "{look:?}: no session was jumped to");
            reopen(&mut ui);
        }
        // The relay workspace starts as its default login whatever was picked.
        let relay = order.iter().position(|w| w == "ws_relay").unwrap() + 1;
        ui.update(|s, _| s.new_agent = Some("codex".into()));
        press(&mut ui, relay);
        let (_, ws, login, open, _) = read(&mut ui);
        assert!(ws.as_deref() == Some("ws_relay") && login.as_deref() == Some("prof_work") && !open, "{look:?}: {login:?}");
        // No login to start as: the row is picked and the sheet stays to ask.
        reopen(&mut ui);
        ui.update(|s, _| {
            for a in &mut s.info.as_mut().unwrap().agents {
                a.available = false;
            }
            s.new_agent = None;
        });
        ui.frame(0.016);
        let other = if relay == 3 { 2 } else { 3 };
        press(&mut ui, other);
        let (_, ws, login, open, _) = read(&mut ui);
        assert!(ws.as_deref() == Some(order[other - 1].as_str()) && login.is_none() && open, "{look:?}: {ws:?} {login:?} {open}");
    }
}

/// A workspace's "+" starts at once as the workspace's default login; with no login to use,
/// it opens the sheet instead.
#[test]
fn a_workspaces_plus_starts_without_the_sheet() {
    let mut app = demo("sidebar");
    app.new_agent = Some("codex".into());
    app.open_new_session_in("ws_relay");
    assert!(!app.new_open);
    assert_eq!(app.new_ws.as_deref(), Some("ws_relay"));
    assert_eq!(app.new_agent.as_deref(), Some("prof_work"), "the workspace's default");
    app.new_agent = Some("codex".into());
    app.open_new_session_in("ws_notes");
    assert!(!app.new_open);
    assert_eq!(app.new_agent.as_deref(), Some("codex"), "no default: the login picked last");
    for a in &mut app.info.as_mut().unwrap().agents {
        a.available = false;
    }
    app.open_new_session_in("ws_notes");
    assert!(app.new_open, "nothing to start as: the sheet asks");
    assert_eq!(app.new_ws.as_deref(), Some("ws_notes"));
}

/// The compact sidebar lays out in both looks and its buttons do what they say: search,
/// collapse, "Show N more", a workspace's "+", and a hovered row's Pin and Archive.
#[test]
fn compact_sidebar_lays_out_and_clicks_through() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let state = |ui: &mut rune::Runtime<model::App>, f: &dyn Fn(&model::App) -> bool| {
        let r = std::rc::Rc::new(std::cell::Cell::new(false));
        let r2 = r.clone();
        ui.update_if(|s, _| {
            r2.set(f(s));
            false
        });
        r.get()
    };
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = open("sidebar", look);
        for k in ["toggle-sidebar", "sidebar-search", "nav-new", "nav-automations", "add-folder", "group-ws_relay", "group-new-ws_relay", "more-ws_relay", "ses_3", "ses_s4"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("search-field").is_none(), "{look:?}: search is behind its button");
        // The search button opens the field in the nav's place.
        click(&mut ui, "sidebar-search");
        assert!(state(&mut ui, &|s| s.search_open));
        assert!(ui.find("search-field").is_some() && ui.find("nav-new").is_none(), "{look:?}");
        click(&mut ui, "sidebar-search");
        assert!(state(&mut ui, &|s| !s.search_open));
        // Show more, then collapse.
        assert!(ui.find("ses_s11").is_none(), "{look:?}: past the newest few");
        click(&mut ui, "more-ws_relay");
        assert!(ui.find("ses_s11").is_some(), "{look:?}: Show more shows the rest");
        click(&mut ui, "group-ws_relay");
        assert!(state(&mut ui, &|s| s.collapsed.contains("ws_relay")));
        assert!(ui.find("ses_1").is_none() && ui.find("ses_3").is_some(), "{look:?}: the pinned one stays");
        // A workspace's "+" starts a session there without the sheet.
        click(&mut ui, "group-new-ws_notes");
        assert!(state(&mut ui, &|s| !s.new_open && s.new_ws.as_deref() == Some("ws_notes") && s.new_agent.is_some()), "{look:?}");

        // The sidebar's edge drags it wider, within limits; a double press puts it back.
        let mut ui = open("sidebar", look);
        let (x, y) = ui.find("sidebar-grip").expect("the sidebar's edge");
        ui.pointer_down(x, y);
        ui.pointer_move(x + 60.0, y);
        ui.frame(0.016);
        ui.pointer_up(x + 60.0, y);
        ui.frame(0.016);
        let wide = crate::look::Theme::new(look).sidebar_w + 60.0;
        assert!(state(&mut ui, &|s| s.sidebar_w.is_some_and(|w| (w - wide).abs() < 1.0)), "{look:?}: dragged 60 pt wider");
        let (x, y) = ui.find("sidebar-grip").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_move(x + 1000.0, y);
        ui.pointer_up(x + 1000.0, y);
        ui.frame(0.016);
        assert!(state(&mut ui, &|s| s.sidebar_w == Some(model::SIDEBAR_MAX_W)), "{look:?}: no wider than the most");

        // Pin and Archive are in each row, shown under the pointer in place of the age;
        // pressing one doesn't open the row.
        let mut ui = open("sidebar-hover", look);
        assert!(ui.find("pin-ses_2").is_some() && ui.find("archive-ses_2").is_some(), "{look:?}");
        click(&mut ui, "archive-ses_2");
        assert!(state(&mut ui, &|s| !s.sessions.iter().any(|x| x.session_id == "ses_2") && s.archived.iter().any(|x| x.session_id == "ses_2" && x.archived_at.is_some())), "{look:?}: a live one goes at once too");
        assert!(ui.find("ses_2").is_none(), "{look:?}: its row is gone");
        assert!(state(&mut ui, &|s| s.screen == Screen::Session("ses_1".into())), "{look:?}: the row didn't open");
        let mut ui = open("sidebar-hover", look);
        click(&mut ui, "pin-ses_2");
        assert!(state(&mut ui, &|s| s.session("ses_2").is_some_and(|x| x.pinned_at.is_some()) && s.pinned_sessions().len() == 2), "{look:?}");
        assert!(state(&mut ui, &|s| s.screen == Screen::Session("ses_1".into())), "{look:?}: the row didn't open");
    }
}

/// Editing or clearing the relay URL is local-admin only: visible on the host's
/// own desktop (`admin == true`), hidden and refused on a paired remote desktop
/// (`admin == false`).
#[test]
fn relay_editor_is_admin_only() {
    use crate::look::Look;
    let open_devices = |look: Look, admin: bool| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let scene = if admin { "settings-devices" } else { "settings-devices-remote" };
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.admin = admin;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    for look in [Look::Mac, Look::Gnome] {
        // Local admin desktop: edit and clear controls are present and toggle the editor.
        let mut ui = open_devices(look, true);
        assert!(ui.find("relay-edit").is_some(), "{look:?}: admin sees Change/Set button");
        assert!(ui.find("relay-clear").is_some(), "{look:?}: admin sees Turn Off button when configured");
        assert!(ui.find("relay-save").is_none(), "{look:?}: editor starts closed");
        click(&mut ui, "relay-edit");
        assert!(ui.find("relay-save").is_some(), "{look:?}: Save appears while editing");
        assert!(ui.find("relay-cancel").is_some(), "{look:?}: Cancel appears while editing");
        click(&mut ui, "relay-cancel");
        assert!(ui.find("relay-save").is_none(), "{look:?}: Cancel closes editor");

        // Paired remote desktop (`admin == false`): no relay mutation controls at all.
        let mut remote_ui = open_devices(look, false);
        assert!(remote_ui.find("relay-edit").is_none(), "{look:?}: remote desktop must not show relay-edit");
        assert!(remote_ui.find("relay-clear").is_none(), "{look:?}: remote desktop must not show relay-clear");
        assert!(remote_ui.find("relay-save").is_none(), "{look:?}: remote desktop must not show relay-save");
        remote_ui.update(|s, _| {
            s.start_relay_edit();
            assert!(!s.relay_editing, "start_relay_edit must be a no-op when !admin");
        });
    }
}

