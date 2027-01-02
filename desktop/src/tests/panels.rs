use super::*;
use crate::bridge;
use crate::model::{self, Conn, Screen};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::json;
use std::time::{Duration, Instant};

/// The terminals follow what the host says: output lands on the right screen, a shell you
/// left closes its tab, and the last tab closing hides the panel.
#[test]
fn terminals_follow_the_host() {
    use crate::bridge::TermCmd;
    use base64::Engine as _;
    let mut app = demo("terminal");
    assert_eq!(app.panel_shown(), Some(model::PanelTab::Terminal));
    assert_eq!(app.terms.tabs.len(), 2);
    let screen = app.terms.current().unwrap().emu.screen_text();
    assert!(screen.contains("test resume_twice ... FAILED") && screen.contains("日本語 ✓"), "{screen}");
    assert_eq!(app.terms.tabs[0].title(), "ses_1", "a terminal is named for its folder");
    assert_eq!(app.terms.tabs[1].title(), "npm run dev", "or for what its shell calls itself");

    let note = |method: &str, params: serde_json::Value| bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: method.into(), params });
    let output = |id: &str, offset: u64, text: &str, replay: bool| {
        let data = base64::engine::general_purpose::STANDARD.encode(text);
        note(m::N_TERMINAL_OUTPUT, json!({"terminal_id": id, "offset": offset, "data": data, "replay": replay}))
    };
    // Output for the terminal that isn't showing goes to its own screen.
    app.apply(output("term_2", 500, "second line\r\n", false));
    assert!(app.terms.tabs[1].emu.screen_text().ends_with("second line"));
    assert!(!app.terms.current().unwrap().emu.screen_text().contains("second line"));

    // A program asking where the cursor is gets its answer as input; one asked in a
    // replay of old output does not get a second.
    app.terms.sent.clear();
    app.apply(output("term_1", 2000, "\x1b[6n", true));
    assert!(app.terms.sent.is_empty(), "{:?}", app.terms.sent);
    app.apply(output("term_1", 2004, "\x1b[6n", false));
    assert!(matches!(&app.terms.sent[..], [TermCmd::Input { id, data }] if id == "term_1" && data.starts_with(b"\x1b[") && data.ends_with(b"R")), "{:?}", app.terms.sent);

    // What has been drawn is acknowledged now and then, so the host sends more.
    app.terms.sent.clear();
    let big = "x".repeat(40_000);
    app.apply(output("term_1", 3000, &big, false));
    assert!(app.terms.sent.is_empty(), "not for every piece");
    app.apply(output("term_1", 43_000, &big, false));
    assert_eq!(app.terms.sent, vec![TermCmd::Ack { id: "term_1".into(), offset: 83_000 }]);

    // Typing goes to the terminal that shows, and brings its view back to the prompt.
    app.terms.sent.clear();
    app.terminal_wheel(1000.0, 17.0);
    assert!(app.terms.current().unwrap().emu.scrolled() > 0);
    app.terminal_input(b"ls\r".to_vec());
    assert_eq!(app.terms.sent, vec![TermCmd::Input { id: "term_1".into(), data: b"ls\r".to_vec() }]);
    assert_eq!(app.terms.current().unwrap().emu.scrolled(), 0);

    // The second terminal's shell ends (you typed `exit`): its tab goes when the host
    // says the terminal is closed.
    let info = |id: &str, exited: bool, removed: bool| {
        let mut t = json!({"terminal_id": id, "cwd": "/home/nico/Code/relay", "shell": "/bin/zsh", "cols": 80, "rows": 24, "created_at": 1000});
        if exited {
            t["exited"] = json!({"code": 0});
        }
        note(m::N_TERMINAL_CHANGED, json!({"terminal": t, "removed": removed}))
    };
    app.apply(info("term_2", true, false));
    assert_eq!(app.terms.tabs.len(), 2, "until the host confirms");
    app.apply(info("term_2", true, true));
    assert_eq!(app.terms.tabs.len(), 1);
    assert_eq!(app.terms.selected.as_deref(), Some("term_1"));
    assert!(app.panel_open);
    // The selected one closing selects a neighbour; the last one closing hides the panel.
    app.apply(info("term_1", false, true));
    assert!(app.terms.tabs.is_empty() && app.terms.selected.is_none());
    assert!(!app.panel_open && app.panel_shown().is_none());

    // A terminal opened from another window shows up as a tab without stealing the view.
    app.apply(info("term_9", false, false));
    assert_eq!(app.terms.tabs.len(), 1);
    assert!(!app.panel_open);

    // A new connection starts from the host's list again.
    app.apply(bridge::FromHost::Connected { admin: true, remote: None });
    assert!(app.terms.tabs.is_empty());
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::Terminals, result: Ok(json!({"terminals": [{"terminal_id": "term_9", "cwd": "/srv", "shell": "/bin/sh", "cols": 80, "rows": 24, "created_at": 1}]})) });
    assert_eq!(app.terms.tabs.len(), 1);
    assert_eq!(app.terms.selected.as_deref(), Some("term_9"));
}

/// The panel is the side questions' and the terminal's: each shows where it belongs.
#[test]
fn the_right_panel_shows_one_tab_at_a_time() {
    use model::PanelTab;
    let mut app = demo("terminal-side");
    assert_eq!(app.panel_shown(), Some(PanelTab::Terminal));
    assert_eq!(crate::panel::tabs(&app), vec![PanelTab::Terminal, PanelTab::Side]);
    assert!(app.trailing_visible() && !app.side_visible());
    app.show_panel(PanelTab::Side);
    assert!(app.side_visible());
    // Side questions belong to their session: elsewhere the panel waits, and comes back.
    app.screen = Screen::Home;
    assert_eq!(app.panel_shown(), None);
    assert_eq!(crate::panel::tabs(&app), vec![PanelTab::Terminal]);
    app.screen = Screen::Session("ses_1".into());
    assert!(app.side_visible());
    // The terminal is the computer's: it stays beside any screen.
    assert!(app.toggle_terminal());
    app.screen = Screen::Home;
    assert_eq!(app.panel_shown(), Some(PanelTab::Terminal));
    assert!(!app.toggle_terminal());
    assert_eq!(app.panel_shown(), None);
    // The terminal's width drags; the side questions have a width of their own, which
    // drags too. A dragged width goes back to the look's.
    let t = crate::look::Theme::new(crate::look::Look::Gnome);
    app.toggle_terminal();
    app.resize_panel(Some(10_000.0), false);
    assert_eq!(app.panel_width(&t), crate::terminal::PANEL_MAX_W);
    app.resize_panel(Some(700.0), false);
    assert_eq!((app.panel_width(&t), app.trailing_width(&t)), (700.0, 700.0));
    app.screen = Screen::Session("ses_1".into());
    app.show_panel(PanelTab::Side);
    assert_eq!(app.panel_width(&t), crate::side::width(&t));
    app.resize_panel(Some(520.0), false);
    assert_eq!((app.panel_width(&t), app.trailing_width(&t)), (520.0, 520.0));
    app.resize_panel(Some(10.0), false);
    assert_eq!(app.panel_width(&t), crate::terminal::PANEL_MIN_W);
    app.show_panel(PanelTab::Terminal);
    assert_eq!(app.panel_width(&t), 700.0, "the terminal's width is as it was");
    app.show_panel(PanelTab::Side);
    app.resize_panel(None, false);
    assert_eq!((app.panel_width(&t), app.side_w, app.panel_w), (crate::side::width(&t), None, Some(700.0)));

    // A new terminal starts in the open session's own folder (its worktree).
    let mut app = demo("terminal");
    if let Some(x) = app.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
        x.worktree = Some(SessionWorktree { path: "/wt/ses_1".into(), branch: "b".into() });
    }
    // A paired device gets no terminal: the host would refuse it.
    app.admin = false;
    assert!(!app.terminal_allowed());
    app.admin = true;
    assert!(app.terminal_allowed());
    if let Some(i) = app.info.as_mut() {
        i.protocol_version = 9;
    }
    assert!(!app.terminal_allowed(), "nor does a host from before terminals");
}

/// The Terminal tab lays out in both looks, and the keyboard is the shell's while it has
/// the focus: every key in order, Tab and Escape included.
#[test]
fn the_terminal_lays_out_and_takes_the_keyboard() {
    use crate::bridge::TermCmd;
    use crate::look::Look;
    use rune::{Key, KeyEvent, Mods};
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let scenes: [(&str, &[&str], &[&str]); 5] = [
        ("terminal", &["panel", "panel-tabs", "panel-tab-terminal", "panel-hide", "panel-grip", "term-tabs", "term-tab-term_1", "term-tab-term_2", "term-close-term_2", "term-new", "term-view", "term-grid", "toggle-terminal"], &["panel-tab-side", "term-ended", "term-note"]),
        ("terminal-home", &["panel", "term-view", "term-grid", "toggle-terminal"], &["panel-tab-side"]),
        ("terminal-side", &["panel-tab-terminal", "panel-tab-side", "term-view", "toggle-side"], &["side-pane"]),
        ("terminal-ended", &["term-tab-term_3", "term-view", "term-ended"], &[]),
        ("terminal-remote", &["panel", "term-note"], &["term-view", "term-tabs", "toggle-terminal"]),
    ];
    for look in [Look::Mac, Look::Gnome] {
        for (scene, there, absent) in scenes {
            let ui = open(scene, look);
            for k in there {
                assert!(ui.find(k).is_some(), "{look:?} {scene}: {k} is not on screen");
            }
            for k in absent {
                assert!(ui.find(k).is_none(), "{look:?} {scene}: {k} should not be on screen");
            }
        }
    }
    let read = |ui: &mut rune::Runtime<model::App>, f: &dyn Fn(&model::App) -> bool| {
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
    let key = |ui: &mut rune::Runtime<model::App>, key: Key, mods: Mods| {
        ui.key(KeyEvent { key, mods });
        ui.frame(0.016);
    };
    let none = Mods::default();
    let ctrl = Mods { ctrl: true, cmd: true, ..none };

    for look in [Look::Mac, Look::Gnome] {
        let mut ui = open("terminal", look);
        // Laying the pane out fits the terminal to it, and tells the host its size.
        assert!(read(&mut ui, &|s| s.terms.fit.is_some_and(|(c, r)| c >= 30 && r >= 20)), "{look:?}: the pane sized the terminal");
        assert!(read(&mut ui, &|s| {
            let fit = s.terms.fit.unwrap();
            s.terms.current().unwrap().emu.size() == fit && s.terms.sent.iter().any(|c| *c == TermCmd::Resize { id: "term_1".into(), cols: fit.0, rows: fit.1 })
        }));
        // The panel is the window's trailing pane, and the cells sit inside it.
        let rect = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
        let (panel, toolbar, view, grid) = (rect(&ui, "panel"), rect(&ui, "toolbar"), rect(&ui, "term-view"), rect(&ui, "term-grid"));
        assert_eq!((panel[0] + panel[2], panel[1], panel[3]), (1280.0, 0.0, 800.0), "{look:?}: {panel:?}");
        assert_eq!(toolbar[0] + toolbar[2], panel[0], "{look:?}: the main pane ends where the panel begins");
        assert!(grid[0] >= view[0] && grid[1] >= view[1] && grid[0] + grid[2] <= view[0] + view[2] && grid[1] + grid[3] <= view[1] + view[3], "{look:?}: {grid:?} in {view:?}");
        assert!(view[2] - grid[2] < 30.0 && view[3] - grid[3] < 40.0, "{look:?}: the cells fill the pane: {grid:?} in {view:?}");
        assert!(ui.elements().iter().any(|e| e.key.as_deref() == Some("term-grid") && e.role == "terminal"));
        // A click in the terminal gives it the keyboard.
        click(&mut ui, "term-view");
        assert!(ui.elements().iter().any(|e| e.key.as_deref() == Some("term-view") && e.focused), "{look:?}: the click focused the terminal");
        ui.update(|s, _| s.terms.sent.clear());
        key(&mut ui, Key::Text("l".into()), none);
        key(&mut ui, Key::Text("s".into()), none);
        key(&mut ui, Key::Text(" ".into()), none);
        key(&mut ui, Key::Tab, none);
        key(&mut ui, Key::Enter, none);
        key(&mut ui, Key::Escape, none);
        key(&mut ui, Key::Up, none);
        let typed = |s: &model::App| -> Vec<u8> {
            s.terms.sent.iter().flat_map(|c| match c {
                TermCmd::Input { id, data } if id == "term_1" => data.clone(),
                other => panic!("unexpected {other:?}"),
            }).collect()
        };
        assert!(read(&mut ui, &|s| typed(s) == b"ls \t\r\x1b\x1b[A"), "{look:?}: every key went to the shell, in order");
        assert!(read(&mut ui, &|s| s.panel_shown() == Some(model::PanelTab::Terminal) && s.screen == Screen::Session("ses_1".into())), "{look:?}: and did nothing else");
        // Ctrl+C is the shell's (on a Mac it arrives as Control with the letter).
        ui.update(|s, _| s.terms.sent.clear());
        if look == Look::Mac {
            key(&mut ui, Key::Text("c".into()), Mods { ctrl: true, ..none });
        } else {
            key(&mut ui, Key::Command('c'), ctrl);
        }
        assert!(read(&mut ui, &|s| typed(s) == b"\x03"), "{look:?}: Ctrl+C interrupts");

        // The other terminal's tab; then "+" asks the host for a third.
        click(&mut ui, "term-tab-term_2");
        assert!(read(&mut ui, &|s| s.terms.selected.as_deref() == Some("term_2")));
        ui.update(|s, _| s.terms.sent.clear());
        key(&mut ui, Key::Text("q".into()), none);
        assert!(read(&mut ui, &|s| s.terms.sent == vec![TermCmd::Input { id: "term_2".into(), data: b"q".to_vec() }]), "{look:?}: the tab you clicked has the keyboard");
        click(&mut ui, "term-new");
        assert!(read(&mut ui, &|s| s.terms.opening));

        // Ctrl+` hides the terminal from inside it, and brings it back with the keyboard.
        let backtick = if look == Look::Mac { KeyEvent { key: Key::Text("`".into()), mods: Mods { ctrl: true, ..none } } } else { KeyEvent { key: Key::Command('`'), mods: ctrl } };
        ui.key(backtick.clone());
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.panel_shown().is_none()), "{look:?}: Ctrl+` hides the terminal");
        assert!(ui.find("panel").is_none());
        ui.key(backtick);
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("term-view").is_some(), "{look:?}: and shows it again");
        ui.update(|s, _| s.terms.sent.clear());
        key(&mut ui, Key::Text("w".into()), none);
        assert!(read(&mut ui, &|s| s.terms.sent == vec![TermCmd::Input { id: "term_2".into(), data: b"w".to_vec() }]), "{look:?}: with the keyboard in it");

        // The panel's own button hides it; the toolbar's shows it.
        click(&mut ui, "panel-hide");
        assert!(ui.find("panel").is_none());
        click(&mut ui, "toggle-terminal");
        assert!(ui.find("term-view").is_some());
    }

    // The first terminal: the button asks the host for a shell, and when it has started
    // the keyboard is already in it.
    let mut ui = open("terminal", Look::Gnome);
    ui.update(|s, _| {
        s.terminals_reset();
        s.terms.selected = None;
        s.panel_open = false;
    });
    ui.frame(0.016);
    click(&mut ui, "toggle-terminal");
    assert!(read(&mut ui, &|s| s.terms.opening && s.terms.tabs.is_empty()));
    assert!(ui.find("term-note").is_some() && ui.find("term-view").is_none(), "it says the shell is starting");
    ui.update(|s, _| s.apply(bridge::FromHost::Reply { tag: bridge::Tag::TerminalOpened, result: Ok(json!({"terminal_id": "term_new", "cwd": "/home/nico/Code/relay", "shell": "/bin/zsh", "cols": 80, "rows": 24, "created_at": 1})) }));
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.find("term-tab-term_new").is_some() && ui.find("term-view").is_some());
    ui.update(|s, _| s.terms.sent.clear());
    key(&mut ui, Key::Text("x".into()), none);
    assert!(read(&mut ui, &|s| s.terms.sent == vec![TermCmd::Input { id: "term_new".into(), data: b"x".to_vec() }]), "the new terminal has the keyboard");

    // The panel's tabs switch what it shows.
    let mut ui = open("terminal-side", Look::Gnome);
    click(&mut ui, "panel-tab-side");
    assert!(ui.find("side-pane").is_some() && ui.find("term-view").is_none());
    // The side questions' edge drags them wider (leftwards); a double press puts it back.
    let own = crate::side::width(&crate::look::Theme::new(Look::Gnome));
    // The panel moves to the side questions' width over a few frames.
    for _ in 0..60 {
        ui.frame(0.016);
    }
    let (x, y) = ui.find("panel-grip").expect("the side questions' edge");
    assert!((x - (1280.0 - own)).abs() < 1.5, "the look's own width to begin with: {x}");
    ui.pointer_down(x, y);
    ui.pointer_move(x - 120.0, y);
    ui.frame(0.016);
    ui.pointer_up(x - 120.0, y);
    ui.frame(0.016);
    assert!(read(&mut ui, &|s| s.side_w.is_some_and(|w| (w - (own + 120.0)).abs() < 1.0) && s.panel_w.is_none()), "dragged 120 pt wider");
    let (x2, y2) = ui.find("panel-grip").unwrap();
    assert!((x - x2 - 120.0).abs() < 1.5, "the edge moved with the pointer: {x} to {x2}");
    ui.pointer_down(x2, y2);
    ui.pointer_up(x2, y2);
    ui.pointer_down(x2, y2);
    ui.pointer_up(x2, y2);
    ui.frame(0.016);
    assert!(read(&mut ui, &|s| s.side_w.is_none()), "a double press puts the look's width back");
    click(&mut ui, "panel-tab-terminal");
    assert!(ui.find("term-view").is_some() && ui.find("side-pane").is_none());
}

/// The terminal against a real host and a real shell, joined in process (no socket): what
/// the app sends is what the host takes, and what the shell prints is what the screen shows.
#[test]
fn a_real_shell_draws_in_the_terminal() {
    use crate::bridge::TermCmd;
    use agenthost_host::api::{serve_connection, Principal};
    use agenthost_proto::jsonrpc::{Message, Request};
    use base64::Engine as _;
    use tokio::sync::mpsc;

    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    let dir = tempfile::Builder::new().prefix("ahd").tempdir_in(root).unwrap();
    let mut cfg = agenthost_host::HostConfig::in_dir(dir.path());
    cfg.home_dir = dir.path().join("home");
    std::fs::create_dir_all(&cfg.home_dir).unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let _shell_env = EnvGuard::new(vec![("AGENTHOST_TERMINAL_SHELL", "/bin/sh".into())]);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let host = agenthost_host::Host::open(cfg).unwrap();
    let (tx, in_rx) = mpsc::channel::<String>(256);
    let (out_tx, mut rx) = mpsc::channel::<String>(1024);
    rt.spawn(serve_connection(host.clone(), Principal::local(), in_rx, out_tx));

    let mut app = model::init();
    app.conn = Conn::Connected;
    app.admin = true;
    let next_id = std::cell::Cell::new(0u64);
    // One request: the notifications that arrive before its response go to the app, as
    // the bridge would hand them over.
    let rpc = |app: &mut model::App, rx: &mut mpsc::Receiver<String>, method: &str, params: serde_json::Value| -> Result<serde_json::Value, String> {
        next_id.set(next_id.get() + 1);
        let id = json!(next_id.get());
        tx.blocking_send(Message::Request(Request::new(id.clone(), method, params)).to_json()).unwrap();
        loop {
            let line = rt.block_on(async { tokio::time::timeout(Duration::from_secs(20), rx.recv()).await }).expect("the host went quiet").expect("the connection closed");
            match Message::parse(&line).unwrap() {
                Message::Response(r) if r.id == id => return match r.error {
                    Some(e) => Err(e.message),
                    None => Ok(r.result.unwrap_or_default()),
                },
                Message::Notification(n) => app.apply(bridge::FromHost::Note(n)),
                _ => {}
            }
        }
    };
    rpc(&mut app, &mut rx, m::HELLO, json!({"protocol_version": PROTOCOL_VERSION, "client_name": "desktop-test", "client_version": "0"})).unwrap();

    // Open the terminal as the app does, in the folder it would pick.
    let opened = rpc(&mut app, &mut rx, m::TERMINAL_OPEN, json!({"cwd": work, "cols": 80, "rows": 24})).unwrap();
    app.show_panel(model::PanelTab::Terminal);
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::TerminalOpened, result: Ok(opened) });
    let id = app.terms.selected.clone().expect("the new terminal is selected");
    assert_eq!(app.panel_shown(), Some(model::PanelTab::Terminal));
    rpc(&mut app, &mut rx, m::TERMINAL_ATTACH, json!({"terminal_id": id})).unwrap();

    // What the app queued for the host goes out in order; what the host sends comes in.
    let b64 = |d: &[u8]| base64::engine::general_purpose::STANDARD.encode(d);
    let mut acks = 0;
    let pump = |app: &mut model::App, rx: &mut mpsc::Receiver<String>, acks: &mut usize, until: &dyn Fn(&model::App) -> bool, what: &str| {
        let t0 = Instant::now();
        loop {
            for cmd in std::mem::take(&mut app.terms.sent) {
                let r = match cmd {
                    TermCmd::Input { id, data } => rpc(app, rx, m::TERMINAL_INPUT, json!({"terminal_id": id, "data": b64(&data)})),
                    TermCmd::Resize { id, cols, rows } => rpc(app, rx, m::TERMINAL_RESIZE, json!({"terminal_id": id, "cols": cols, "rows": rows})),
                    TermCmd::Ack { id, offset } => {
                        *acks += 1;
                        rpc(app, rx, m::TERMINAL_ACK, json!({"terminal_id": id, "offset": offset}))
                    }
                };
                r.unwrap_or_else(|e| panic!("the host refused what the app sent: {e}"));
            }
            if until(app) {
                return;
            }
            assert!(t0.elapsed() < Duration::from_secs(30), "timed out waiting for {what}; screen:\n{}", app.terms.current().map(|t| t.emu.screen_text()).unwrap_or_default());
            // Anything the host has to say, without waiting on a response.
            rpc(app, rx, m::TERMINAL_LIST, json!({})).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let screen = |a: &model::App| a.terms.current().map(|t| t.emu.screen_text()).unwrap_or_default();

    // The pane's size reaches the program, and typing reaches the shell.
    app.terminal_fit(100.0 * 8.0 + 16.0, 30.0 * 16.0 + 16.0, (8.0, 16.0));
    assert_eq!(app.terms.fit, Some((100, 30)));
    app.terminal_input(b"echo desk-$((40+2)) $(basename \"$PWD\") $(stty size | tr ' ' x)\n".to_vec());
    pump(&mut app, &mut rx, &mut acks, &|a| screen(a).contains("desk-42 work 30x100"), "the command's output");

    // A flood: two megabytes arrive whole because the app acknowledges as it draws.
    app.terminal_input(b"head -c 2000000 /dev/zero | tr '\\0' x; echo; echo flood-$((1+1))-over\n".to_vec());
    pump(&mut app, &mut rx, &mut acks, &|a| screen(a).contains("flood-2-over"), "the end of the flood");
    assert!(acks >= 20, "the app acknowledged along the way ({acks} times)");
    let s = screen(&app);
    assert!(s.lines().any(|l| l.len() == 100 && l.bytes().all(|b| b == b'x')), "the flood's last lines are on screen:\n{s}");

    // Leaving the shell: the host says it ended, and closing takes the tab and the panel.
    app.terminal_input(b"exit\n".to_vec());
    pump(&mut app, &mut rx, &mut acks, &|a| a.terms.tabs.first().is_some_and(|t| t.info.exited.is_some()), "the shell to end");
    assert_eq!(app.terms.tabs[0].info.exited.and_then(|e| e.code), Some(0));
    rpc(&mut app, &mut rx, m::TERMINAL_CLOSE, json!({"terminal_id": id})).unwrap();
    pump(&mut app, &mut rx, &mut acks, &|a| a.terms.tabs.is_empty(), "the tab to close");
    assert!(app.panel_shown().is_none(), "the last terminal closing hides the panel");
    assert!(host.terminals.list().is_empty());
}

/// Changes and Files belong to the open session: they show where it has them, fill from
/// the host's answers and reload when the agent's turn ends.
#[test]
fn changes_and_files_follow_the_open_session() {
    use crate::files::Load;
    use model::PanelTab;
    let mut app = demo("changes");
    assert_eq!(app.panel_shown(), Some(PanelTab::Changes));
    assert_eq!(crate::panel::tabs(&app), vec![PanelTab::Terminal, PanelTab::Changes, PanelTab::Files]);
    assert_eq!(app.changed_files(), Some(3));
    let f = app.browse.diff.files();
    assert_eq!(f.iter().map(|f| (f.path(), f.additions(), f.deletions())).collect::<Vec<_>>(), [("src/net/backoff.rs", 2, 1), ("src/net/mod.rs", 2, 1), ("tests/backoff.rs", 3, 0)]);
    // The tree carries the diff's counts, folders first.
    let node = |app: &model::App, id: &str| app.browse.tree.get(id).and_then(|n| n.data).unwrap();
    assert_eq!((node(&app, "src/net/backoff.rs").added, node(&app, "src/net/backoff.rs").removed), (2, 1));
    assert!(node(&app, "tests/backoff.rs").new);
    assert_eq!(node(&app, "README.md"), crate::files::Change::default());
    assert!(app.browse.tree.get("src/net").is_some_and(|n| n.dir));

    // Answers for another session are dropped.
    app.changes_loaded("ses_2", Ok(SessionChanges { branch: "x".into(), base: "0".into(), against: None, patch: String::new(), truncated: false }));
    assert_eq!(app.changed_files(), Some(3));

    // A file opens in the Files tab: tabs become four-column stops, lines are counted.
    app.open_file("src/net");
    assert!(app.browse.open().is_none(), "a folder isn't a file to open");
    app.open_file("src/net/backoff.rs");
    assert_eq!(app.panel_shown(), Some(PanelTab::Files));
    assert_eq!(app.browse.open().map(|f| &f.load), Some(&Load::Loading));
    app.file_read("ses_1", "src/net/mod.rs", Ok(SessionFile { path: "src/net/mod.rs".into(), size: 1, text: Some("x".into()), truncated: false, mime: None }));
    assert_eq!(app.browse.open().map(|f| &f.load), Some(&Load::Loading), "an answer for another file is dropped");
    app.file_read("ses_1", "src/net/backoff.rs", Ok(SessionFile { path: "src/net/backoff.rs".into(), size: 140, text: Some(crate::demo::SAMPLE_FILE.into()), truncated: false, mime: None }));
    let open = app.browse.open().unwrap();
    assert_eq!((open.lines.len(), open.lang, open.binary), (8, Some("rust"), false));
    let (a, b) = open.lines[4];
    assert_eq!(&open.text[a as usize..b as usize], "    base: Duration,");
    assert!(!open.highlights.is_empty(), "Rust is coloured");
    // A file that isn't text says so instead.
    app.open_file("Cargo.lock");
    app.file_read("ses_1", "Cargo.lock", Ok(SessionFile { path: "Cargo.lock".into(), size: 2048, text: None, truncated: false, mime: None }));
    assert!(app.browse.open().unwrap().binary);
    app.close_file();

    // Filtering keeps the folders that lead to a match.
    app.browse.filter.replace_text("retry");
    app.apply_file_filter();
    assert!(app.browse.tree.is_filtering() && app.browse.tree.is_match("src/net/retry.rs") && !app.browse.tree.is_match("README.md"));
    app.browse.filter.replace_text("");
    app.apply_file_filter();
    assert!(!app.browse.tree.is_filtering());

    // Another session: its own state. One without a branch of its own has no Changes.
    app.screen = Screen::Session("ses_2".into());
    app.files_sync();
    assert_eq!((app.browse.session.as_deref(), app.changed_files()), (Some("ses_2"), None));
    if let Some(x) = app.sessions.iter_mut().find(|x| x.session_id == "ses_2") {
        x.worktree = None;
    }
    assert_eq!(crate::panel::tabs(&app), vec![PanelTab::Terminal, PanelTab::Files]);
    app.panel_tab = PanelTab::Changes;
    assert_eq!(app.panel_shown(), None);
    // Elsewhere, and on a host from before protocol 11, neither tab shows.
    app.screen = Screen::Home;
    assert_eq!(crate::panel::tabs(&app), vec![PanelTab::Terminal]);
    app.screen = Screen::Session("ses_1".into());
    if let Some(i) = app.info.as_mut() {
        i.protocol_version = 10;
    }
    assert!(!app.files_available() && !app.changes_available());

    assert_eq!(crate::files::expand_tabs("a\tb\n\t\tc"), "a   b\n        c");
}

/// The Changes and Files tabs lay out in both looks, and a click goes from the diff to a
/// file and back to the tree.
#[test]
fn changes_and_files_lay_out() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let scenes: [(&str, &[&str], &[&str]); 4] = [
        ("changes", &["panel", "panel-tab-terminal", "panel-tab-changes", "panel-tab-files", "panel-grip", "changes-bar", "changes-summary", "changes-unified", "changes-split", "files-refresh", "changes-diff", "changes-open-0", "toggle-changes"], &["changes-note", "files-body", "panel-tab-side"]),
        ("changes-split", &["changes-diff", "changes-split"], &["changes-note"]),
        ("files", &["files-bar", "files-filter", "files-tree", "src/net/backoff.rs", "README.md"], &["changes-body", "file-view", "files-note"]),
        ("file-open", &["file-bar", "file-back", "file-path", "file-meta", "file-show-changes", "file-view", "file-rows", "L0", "L7"], &["files-tree", "file-note", "L8"]),
    ];
    for look in [Look::Mac, Look::Gnome] {
        for (scene, there, absent) in scenes {
            let ui = open(scene, look);
            for k in there {
                assert!(ui.find(k).is_some(), "{look:?} {scene}: {k} is not on screen");
            }
            for k in absent {
                assert!(ui.find(k).is_none(), "{look:?} {scene}: {k} should not be on screen");
            }
        }
    }
    let read = |ui: &mut rune::Runtime<model::App>, f: &dyn Fn(&model::App) -> bool| {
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
        let mut ui = open("changes", look);
        let rect = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
        // The diff fills the panel under its bar.
        let (panel, bar, diff) = (rect(&ui, "panel"), rect(&ui, "changes-bar"), rect(&ui, "changes-diff"));
        assert_eq!((diff[0], diff[2]), (panel[0], panel[2]), "{look:?}: {diff:?} in {panel:?}");
        assert!(diff[1] >= bar[1] + bar[3] && (diff[1] + diff[3] - 800.0).abs() < 1.0 && diff[3] > 500.0, "{look:?}: {diff:?} under {bar:?}");
        click(&mut ui, "changes-split");
        assert!(read(&mut ui, &|s| s.browse.diff.mode() == rune_kit::diff::DiffMode::Split), "{look:?}");
        // From a file's header in the diff to the file itself.
        click(&mut ui, "changes-open-0");
        assert!(read(&mut ui, &|s| s.panel_shown() == Some(model::PanelTab::Files) && s.browse.open().is_some_and(|f| f.path == "src/net/backoff.rs")), "{look:?}");
        assert!(ui.find("file-note").is_some(), "{look:?}: it says it is loading");
        ui.update(|s, _| s.file_read("ses_1", "src/net/backoff.rs", Ok(SessionFile { path: "src/net/backoff.rs".into(), size: 140, text: Some(crate::demo::SAMPLE_FILE.into()), truncated: false, mime: None })));
        ui.frame(0.016);
        ui.frame(0.016);
        // Line numbers sit left of the code, one line under the other.
        let (l0, l1, view) = (rect(&ui, "L0"), rect(&ui, "L1"), rect(&ui, "file-view"));
        assert!(l0[0] >= view[0] && l1[1] > l0[1] && l1[1] - l0[1] < 30.0, "{look:?}: {l0:?} {l1:?} in {view:?}");
        // Back to where it changed, then to the tree.
        click(&mut ui, "file-show-changes");
        assert!(read(&mut ui, &|s| s.panel_shown() == Some(model::PanelTab::Changes)), "{look:?}");
        click(&mut ui, "panel-tab-files");
        click(&mut ui, "file-back");
        assert!(ui.find("files-tree").is_some() && ui.find("file-view").is_none(), "{look:?}");
        click(&mut ui, "toggle-changes");
        click(&mut ui, "toggle-changes");
        assert!(ui.find("panel").is_none(), "{look:?}: the toolbar's button hides the panel from Changes");
    }
}

/// The Browser tab lays out in both looks; the tab on screen is the one attached to, a click
/// lands on the page where you clicked, keys go to the page, and a tab of yours follows the
/// panel's size while an agent's keeps its own.
#[test]
fn the_browser_lays_out_and_sends_what_you_do() {
    use crate::bridge::BrowserCmd;
    use crate::look::Look;
    use rune::{Key, KeyEvent, Mods};
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let scenes: [(&str, &[&str], &[&str]); 4] = [
        (
            "browser",
            &["panel", "panel-tab-browser", "panel-tab-terminal", "browser-tabs", "t-tab_agent", "t-tab_mine", "browser-new", "browser-back", "browser-forward", "browser-reload", "browser-url", "browser-view", "browser-ask", "browser-allow", "browser-deny", "browser-owner", "browser-clear", "toggle-browser"],
            &["browser-note", "browser-error", "browser-clear-confirm"],
        ),
        ("browser-empty", &["panel", "browser-note", "browser-url", "browser-new", "browser-clear"], &["browser-view", "browser-owner"]),
        ("browser-missing", &["panel", "browser-note"], &["browser-url", "browser-view"]),
        ("browser-remote", &[], &["panel-tab-browser", "toggle-browser", "browser-view"]),
    ];
    for look in [Look::Mac, Look::Gnome] {
        for (scene, there, absent) in scenes {
            let ui = open(scene, look);
            for k in there {
                assert!(ui.find(k).is_some(), "{look:?} {scene}: {k} is not on screen");
            }
            for k in absent {
                assert!(ui.find(k).is_none(), "{look:?} {scene}: {k} should not be on screen");
            }
        }
    }
    let read = |ui: &mut rune::Runtime<model::App>, f: &dyn Fn(&model::App) -> bool| {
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
    let inputs = |s: &model::App| -> Vec<BrowserInput> {
        s.web.sent.iter().filter_map(|c| match c {
            BrowserCmd::Input { tab, input } if tab == "tab_agent" => Some(input.clone()),
            _ => None,
        }).collect()
    };
    let none = Mods::default();

    for look in [Look::Mac, Look::Gnome] {
        let mut ui = open("browser", look);
        assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_agent") && s.web.view.is_some()), "{look:?}: the agent's tab is on screen");
        assert!(read(&mut ui, &|s| s.web.url.text == "https://staging.relay.example.com/settings"), "{look:?}: the address shows");
        // An agent's tab keeps its size: the picture is scaled to the view.
        assert!(read(&mut ui, &|s| !s.web.sent.iter().any(|c| matches!(c, BrowserCmd::Resize { .. }))), "{look:?}: no resize of the agent's tab");

        // A click in the middle of the view is a click in the middle of the page.
        ui.update(|s, _| s.web.sent.clear());
        click(&mut ui, "browser-view");
        assert!(ui.elements().iter().any(|e| e.key.as_deref() == Some("browser-view") && e.focused), "{look:?}: the click gave the page the keyboard");
        let clicks: Vec<(BrowserPointer, f32, f32)> = {
            let r = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
            let r2 = r.clone();
            ui.update_if(|s, _| {
                *r2.borrow_mut() = inputs(s).into_iter().filter_map(|i| match i {
                    BrowserInput::Mouse { phase, x, y, .. } if phase != BrowserPointer::Move => Some((phase, x, y)),
                    _ => None,
                }).collect();
                false
            });
            r.take()
        };
        assert_eq!(clicks.iter().map(|c| c.0).collect::<Vec<_>>(), vec![BrowserPointer::Down, BrowserPointer::Up], "{look:?}");
        let (_, x, y) = clicks[0];
        assert!((x - 640.0).abs() < 4.0 && (y - 400.0).abs() < 4.0, "{look:?}: the page's centre, not ({x}, {y})");

        // Keys go to the page, in order; ⌘/Ctrl+A selects in the page; ⌘/Ctrl+L goes to the address.
        ui.update(|s, _| s.web.sent.clear());
        for k in [Key::Text("h".into()), Key::Text("i".into()), Key::Enter, Key::Tab, Key::Backspace] {
            ui.key(KeyEvent { key: k, mods: none });
            ui.frame(0.016);
        }
        let cmd = if look == Look::Mac { Mods { cmd: true, logo: true, ..none } } else { Mods { cmd: true, ctrl: true, ..none } };
        ui.key(KeyEvent { key: Key::Command('a'), mods: cmd });
        ui.frame(0.016);
        let keys: Vec<(String, Option<String>, bool)> = {
            let r = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
            let r2 = r.clone();
            ui.update_if(|s, _| {
                *r2.borrow_mut() = inputs(s).into_iter().filter_map(|i| match i {
                    BrowserInput::Key { key, text, mods } => Some((key, text, mods.ctrl || mods.meta)),
                    _ => None,
                }).collect();
                false
            });
            r.take()
        };
        assert_eq!(
            keys,
            vec![
                ("h".to_string(), Some("h".to_string()), false),
                ("i".into(), Some("i".into()), false),
                ("Enter".into(), None, false),
                ("Tab".into(), None, false),
                ("Backspace".into(), None, false),
                ("a".into(), None, true),
            ],
            "{look:?}"
        );
        ui.key(KeyEvent { key: Key::Command('l'), mods: cmd });
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.web.url.focused), "{look:?}: the address field has the keyboard");

        // Your own tab: it follows the panel's size, and waits for its own picture.
        click(&mut ui, "t-tab_mine");
        assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_mine") && s.web.shown.page().is_none()), "{look:?}");
        assert!(read(&mut ui, &|s| {
            let (w, h) = s.web.view.unwrap();
            s.web.sent.iter().any(|c| matches!(c, BrowserCmd::Resize { tab, width, height, .. } if tab == "tab_mine" && width.abs_diff(w.round() as u32) <= 1 && height.abs_diff(h.round() as u32) <= 1))
        }), "{look:?}: your tab is resized to the view");

        // The open session's agent opens another tab: the panel follows it.
        ui.update(|s, _| {
            let mut b = s.web.browsers["ws_relay"].clone();
            b.tabs.push(BrowserTab { tab_id: "tab_new".into(), url: "https://accounts.example.com/".into(), title: "Sign in".into(), loading: true, session_id: Some("ses_1".into()), width: 1280, height: 800, scale: 1.0, can_go_back: false, can_go_forward: false, opener_id: None, favicon: None, cursor: None, dialog: None, passkey_prompt: 0 });
            s.browser_changed(b);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_new")), "{look:?}: the agent's new tab is on screen");
        assert!(ui.find("browser-stop").is_some(), "{look:?}: a loading page can be stopped");

        // Signing out asks first.
        click(&mut ui, "browser-clear");
        assert!(ui.find("browser-clear-confirm").is_some());

        // Hiding the panel stops the frames; the toolbar's button brings them back.
        click(&mut ui, "panel-hide");
        assert!(read(&mut ui, &|s| s.web.attached.is_none() && s.web.shown.tab().is_none()), "{look:?}: hidden, nothing attached");
        click(&mut ui, "toggle-browser");
        assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_new")), "{look:?}: shown again, attached again");
    }

    // A tab the host can't attach to is dropped, not tried on every poll.
    let mut ui = open("browser", Look::Gnome);
    ui.update(|s, _| {
        s.browser_attach_failed("tab_agent", "Page.startScreencast took longer than 20s");
        // Said, with the host's reason, not swallowed.
        let e = s.error.take().unwrap_or_default();
        assert!(e.contains("Page.startScreencast took longer than 20s") && e.contains("try again"), "{e}");
    });
    for _ in 0..5 {
        ui.frame(0.016);
    }
    assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_mine")), "the other tab is shown instead");
    ui.update(|s, _| {
        let mut b = s.web.browsers["ws_relay"].clone();
        b.tabs.push(BrowserTab { tab_id: "tab_agent".into(), url: "https://x.example/".into(), title: "X".into(), loading: false, session_id: None, width: 800, height: 600, scale: 1.0, can_go_back: false, can_go_forward: false, opener_id: None, favicon: None, cursor: None, dialog: None, passkey_prompt: 0 });
        s.browser_changed(b);
    });
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_mine")), "and not picked again by itself");
    // Pressing its tab is asking for it: it is tried once more.
    click(&mut ui, "t-tab_agent");
    assert!(read(&mut ui, &|s| s.web.attached.as_deref() == Some("tab_agent")), "pressed, so tried again");
    // With every tab unshowable, the panel says so instead of inviting you to type an address.
    ui.update(|s, _| {
        s.browser_attach_failed("tab_agent", "no such tab");
        s.browser_attach_failed("tab_mine", "no such tab");
        s.error = None;
        let mut b = s.web.browsers["ws_relay"].clone();
        b.tabs = vec![BrowserTab { tab_id: "tab_mine".into(), url: "https://x.example/".into(), title: "X".into(), loading: false, session_id: None, width: 800, height: 600, scale: 1.0, can_go_back: false, can_go_forward: false, opener_id: None, favicon: None, cursor: None, dialog: None, passkey_prompt: 0 }];
        s.browser_changed(b);
    });
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.starts_with("This page could not be shown"))), "the panel says the page could not be shown");

    // The view maps points to the page: letterboxed, centred.
    let mut app = model::init();
    app.web.view = Some((600.0, 600.0));
    app.web.shown.set_tab(Some("t".into()));
    app.web.shown.show("t", 1, 4, 2, vec![0; 32], (1200, 600));
    assert_eq!(app.browser_point(300.0, 300.0), Some((600.0, 300.0, 0.5)));
    assert_eq!(app.browser_point(0.0, 150.0), Some((0.0, 0.0, 0.5)));
    assert_eq!(app.browser_point(300.0, 100.0), None, "above the picture is not the page");
}

/// Every tab on show is drawn for the display, not only the first one opened, and the tabs
/// behave as a browser's: a page's new tab opens beside it and comes to the front, closing
/// one shows its neighbour at once, and the usual keys work.
#[test]
fn the_browser_keeps_every_tab_sharp_and_its_tabs_behave_like_a_browsers() {
    use crate::bridge::BrowserCmd;
    use rune::{Key, KeyEvent, Mods};
    // A display with one and a half pixels to the point (a 4K screen at 150%).
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::new(true, 1.5));
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "browser").unwrap().1;
    ui.update(move |s, _| f(s));
    let settle = |ui: &mut rune::Runtime<model::App>| (0..3).for_each(|_| { ui.frame(0.016); });
    settle(&mut ui);
    fn get<T: 'static>(ui: &mut rune::Runtime<model::App>, f: impl Fn(&model::App) -> T + 'static) -> T {
        let r = std::rc::Rc::new(std::cell::RefCell::new(None));
        let r2 = r.clone();
        ui.update_if(move |s, _| {
            *r2.borrow_mut() = Some(f(s));
            false
        });
        r.take().unwrap()
    }
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        (0..3).for_each(|_| { ui.frame(0.016); });
    };
    let resizes = |ui: &mut rune::Runtime<model::App>, of: &'static str| -> Vec<(u32, u32, f32)> {
        get(ui, move |s| s.web.sent.iter().filter_map(|c| match c {
            BrowserCmd::Resize { tab, width, height, scale } if tab == of => Some((*width, *height, *scale)),
            _ => None,
        }).collect())
    };
    let tab = |id: &str, w: u32, h: u32, scale: f32, opener: Option<&str>| BrowserTab { tab_id: id.into(), url: format!("https://{id}.example/"), title: id.into(), loading: false, session_id: None, width: w, height: h, scale, can_go_back: false, can_go_forward: false, opener_id: opener.map(str::to_string), favicon: None, cursor: None, dialog: None, passkey_prompt: 0 };
    let strip = |ui: &mut rune::Runtime<model::App>| -> Vec<String> { get(ui, |s| s.browser_tabs().iter().map(|t| t.tab_id.clone()).collect()) };
    let front = |ui: &mut rune::Runtime<model::App>| -> Option<String> { get(ui, |s| s.browser_tab().map(|t| t.tab_id.clone())) };

    // The agent's tab keeps the size the agent works at; only its sharpness may follow.
    assert_eq!(front(&mut ui).as_deref(), Some("tab_agent"));
    assert!(resizes(&mut ui, "tab_agent").iter().all(|r| (r.0, r.1) == (1280, 800) && r.2 >= 1.0 && r.2 <= 3.0), "{:?}", resizes(&mut ui, "tab_agent"));

    // Your own tab takes the view's size at the display's 1.5.
    click(&mut ui, "t-tab_mine");
    let (vw, vh) = get(&mut ui, |s| s.web.view.unwrap());
    let (w, h) = (vw.round() as u32, vh.round() as u32);
    // (Twice at most: the view grows as the agent tab's "Opened by" line goes.)
    let asked = resizes(&mut ui, "tab_mine");
    assert!(asked.len() <= 2 && asked.last() == Some(&(w, h, 1.5)) && asked.iter().all(|r| r.2 == 1.5), "the view's size at the display's sharpness: {asked:?}");
    // The host did it. The page then opens a tab of its own: it is as large and as sharp,
    // stands right after its opener, and comes to the front.
    ui.update(move |s, _| {
        let mut b = s.web.browsers["ws_relay"].clone();
        let mine = b.tabs.iter_mut().find(|t| t.tab_id == "tab_mine").unwrap();
        (mine.width, mine.height, mine.scale) = (w, h, 1.5);
        b.tabs.push(tab("tab_pop", w, h, 1.5, Some("tab_mine")));
        s.browser_changed(b);
    });
    settle(&mut ui);
    assert_eq!(front(&mut ui).as_deref(), Some("tab_pop"));
    assert_eq!(strip(&mut ui), ["tab_mine", "tab_pop", "tab_agent"]);
    assert!(resizes(&mut ui, "tab_pop").is_empty(), "already fitted, nothing to ask");

    // A tab that isn't sharp yet (opened by an older host, or left at another size) is
    // fitted when it comes on show, though the view itself has not changed size.
    ui.update(move |s, _| {
        let mut b = s.web.browsers["ws_relay"].clone();
        b.tabs.push(tab("tab_soft", w, h, 1.0, None));
        s.browser_changed(b);
        s.select_browser_tab("tab_soft");
    });
    settle(&mut ui);
    assert_eq!(resizes(&mut ui, "tab_soft"), vec![(w, h, 1.5)]);

    // Its picture, made for this view, is drawn pixel for pixel from the top left: 1.5
    // picture pixels to the point, not stretched to the view.
    ui.update(move |s, _| {
        let mut b = s.web.browsers["ws_relay"].clone();
        b.tabs.iter_mut().find(|t| t.tab_id == "tab_soft").unwrap().scale = 1.5;
        s.browser_changed(b);
        let (pw, ph) = ((w as f32 * 1.5).round() as u32, (h as f32 * 1.5).round() as u32);
        assert!(s.web.shown.show("tab_soft", 1, pw, ph, vec![0; (pw * ph * 4) as usize], (w, h)));
        let [x, y, dw, dh] = s.browser_placed().unwrap();
        assert_eq!((x, y), (0.0, 0.0));
        assert!((dw * 1.5 - pw as f32).abs() < 0.01 && (dh * 1.5 - ph as f32).abs() < 0.01, "{dw}x{dh} points for {pw}x{ph} pixels");
        let (px, py, _) = s.browser_point(100.0, 50.0).unwrap();
        assert!((px - 100.0).abs() < 0.5 && (py - 50.0).abs() < 0.5, "a point of the view is that point of the page: ({px}, {py})");
    });
    settle(&mut ui);
    assert!(ui.find("browser-picture").is_some());

    // The page's own icon is in its tab, the pointer is the one the page asks for, and a
    // question the page asks waits in a bar with its answers.
    ui.update(|s, _| {
        use base64::Engine as _;
        let mut file = vec![];
        {
            let mut e = png::Encoder::new(&mut file, 2, 2);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&[255; 16]).unwrap();
        }
        let mut b = s.web.browsers["ws_relay"].clone();
        let t = b.tabs.iter_mut().find(|t| t.tab_id == "tab_soft").unwrap();
        t.favicon = Some(base64::engine::general_purpose::STANDARD.encode(&file));
        t.cursor = Some("pointer".into());
        t.dialog = Some(BrowserDialog { kind: "confirm".into(), message: "Leave the queue?".into(), default_text: None });
        s.browser_changed(b);
    });
    settle(&mut ui);
    for k in ["browser-dialog", "browser-dialog-ok", "browser-dialog-cancel", "browser-site", "browser-url"] {
        assert!(ui.find(k).is_some(), "{k} is not on screen");
    }
    assert!(ui.elements().iter().any(|e| e.text.as_deref() == Some("Leave the queue?")), "the page's question shows");
    let (x, y) = ui.find("browser-view").unwrap();
    ui.pointer_move(x, y);
    settle(&mut ui);
    assert_eq!(ui.cursor(), rune::Cursor::Pointer, "the hand the page asked for");
    ui.update(|s, _| {
        let mut b = s.web.browsers["ws_relay"].clone();
        let t = b.tabs.iter_mut().find(|t| t.tab_id == "tab_soft").unwrap();
        (t.cursor, t.dialog) = (None, None);
        s.browser_changed(b);
    });
    settle(&mut ui);
    assert!(ui.find("browser-dialog").is_none());
    assert_eq!(ui.cursor(), rune::Cursor::Default);

    // Closing the tab on show brings its right neighbour forward, at once; the last one's
    // left neighbour.
    assert_eq!(strip(&mut ui), ["tab_mine", "tab_pop", "tab_agent", "tab_soft"]);
    ui.update(|s, _| {
        s.select_browser_tab("tab_pop");
        s.close_browser_tab("tab_pop");
    });
    settle(&mut ui);
    assert_eq!((strip(&mut ui), front(&mut ui).as_deref()), (vec!["tab_mine".to_string(), "tab_agent".into(), "tab_soft".into()], Some("tab_agent")), "gone before the host says so");
    ui.update(|s, _| {
        s.select_browser_tab("tab_soft");
        s.close_browser_tab("tab_soft");
    });
    settle(&mut ui);
    assert_eq!(front(&mut ui).as_deref(), Some("tab_agent"));
    // A tab in the background closes without the one on show changing.
    ui.update(|s, _| s.close_browser_tab("tab_mine"));
    settle(&mut ui);
    assert_eq!((strip(&mut ui), front(&mut ui).as_deref()), (vec!["tab_agent".to_string()], Some("tab_agent")));
    // The host says they are gone.
    ui.update(|s, _| {
        let mut b = s.web.browsers["ws_relay"].clone();
        b.tabs.retain(|t| t.tab_id == "tab_agent");
        b.tabs.push(tab("tab_b", 800, 600, 1.5, None));
        b.tabs.push(tab("tab_c", 800, 600, 1.5, None));
        s.browser_changed(b);
    });
    settle(&mut ui);
    assert_eq!(strip(&mut ui), ["tab_agent", "tab_b", "tab_c"]);

    // The keys, with the page holding the keyboard: next and previous tab, a tab by number,
    // close, new, and reopen the one closed last.
    click(&mut ui, "browser-view");
    let none = Mods::default();
    let ctrl = Mods { cmd: true, ctrl: true, ..none };
    let key = |ui: &mut rune::Runtime<model::App>, key: Key, mods: Mods| {
        ui.key(KeyEvent { key, mods });
        (0..3).for_each(|_| { ui.frame(0.016); });
    };
    key(&mut ui, Key::Tab, Mods { ctrl: true, ..none });
    assert_eq!(front(&mut ui).as_deref(), Some("tab_b"));
    key(&mut ui, Key::Tab, Mods { ctrl: true, shift: true, ..none });
    key(&mut ui, Key::Tab, Mods { ctrl: true, shift: true, ..none });
    assert_eq!(front(&mut ui).as_deref(), Some("tab_c"), "round the end");
    key(&mut ui, Key::Command('1'), ctrl);
    assert_eq!(front(&mut ui).as_deref(), Some("tab_agent"));
    key(&mut ui, Key::Command('9'), ctrl);
    assert_eq!(front(&mut ui).as_deref(), Some("tab_c"), "9 is the last tab");
    key(&mut ui, Key::Command('w'), ctrl);
    assert_eq!((strip(&mut ui), front(&mut ui).as_deref()), (vec!["tab_agent".to_string(), "tab_b".into()], Some("tab_b")));
    assert!(!get(&mut ui, |s| s.web.opening));
    click(&mut ui, "browser-view");
    key(&mut ui, Key::Command('t'), Mods { shift: true, ..ctrl });
    assert!(get(&mut ui, |s| s.web.opening), "the closed tab's page is being opened again");
    ui.update(|s, _| s.browser_opened(Ok(tab("tab_c2", 800, 600, 1.5, None))));
    settle(&mut ui);
    assert_eq!(front(&mut ui).as_deref(), Some("tab_c2"));
    click(&mut ui, "browser-view");
    key(&mut ui, Key::Command('t'), ctrl);
    assert!(get(&mut ui, |s| s.web.opening && s.web.url.focused), "a new tab is opening, and the address field has the keyboard");
    assert!(get(&mut ui, |s| s.web.url.text.is_empty()), "and is empty, not the last page's address");
    // The tabs' keys work from the address field too.
    key(&mut ui, Key::Tab, Mods { ctrl: true, ..none });
    assert_eq!(front(&mut ui).as_deref(), Some("tab_agent"), "next tab, round the end, from the address field");
    key(&mut ui, Key::Tab, Mods { ctrl: true, ..none });
    assert_eq!(front(&mut ui).as_deref(), Some("tab_b"));
    key(&mut ui, Key::Tab, Mods { ctrl: true, ..none });
    assert_eq!(front(&mut ui).as_deref(), Some("tab_c2"));

    // A drag along the strip puts a tab where it is dropped.
    ui.update(|s, _| s.move_browser_tab("tab_c2", 0));
    settle(&mut ui);
    assert_eq!(strip(&mut ui), ["tab_c2", "tab_agent", "tab_b"]);
    // A middle click on a tab closes it.
    let (x, y) = ui.find("t-tab_b").unwrap();
    ui.button_down(x, y, rune::PointerButton::Middle);
    ui.button_up(x, y, rune::PointerButton::Middle);
    settle(&mut ui);
    assert_eq!(strip(&mut ui), ["tab_c2", "tab_agent"]);
}

/// Puts `$AGENTHOST_BROWSER` back as it was.
struct BrowserEnv(Option<std::ffi::OsString>);
impl Drop for BrowserEnv {
    fn drop(&mut self) {
        match &self.0 {
            Some(v) => std::env::set_var("AGENTHOST_BROWSER", v),
            None => std::env::remove_var("AGENTHOST_BROWSER"),
        }
    }
}

/// The browser's protocol against a real host, in process: the app reads what the host says
/// about its browser, and a paired phone gets none. Chromium itself starts only when asked
/// (`AGENTHOST_TEST_BROWSER=1`, as the host's `browser_core` is): then a tab opens. Otherwise
/// the host's browser is a program that exits at once, and the panel shows why nothing
/// started. A real Chromium is not for every run: inside an agent's sandbox it aborts as it
/// starts, and each abort is a core dump and a crash notice on the desktop.
#[test]
fn the_browser_against_a_real_host() {
    use agenthost_host::api::{serve_connection, Principal};
    use agenthost_proto::jsonrpc::{Message, Request};
    use tokio::sync::mpsc;

    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let real = std::env::var_os("AGENTHOST_TEST_BROWSER").is_some();
    let _env = BrowserEnv(std::env::var_os("AGENTHOST_BROWSER"));
    if !real {
        let stand_in = ["/usr/bin/false", "/bin/false"].into_iter().find(|p| std::path::Path::new(p).is_file()).expect("no `false` to stand in for the browser");
        std::env::set_var("AGENTHOST_BROWSER", stand_in);
    }
    let root = std::env::var_os("AGENTHOST_TEST_TMP").unwrap_or_else(|| std::env::temp_dir().into_os_string());
    let dir = tempfile::Builder::new().prefix("ahd").tempdir_in(root).unwrap();
    let mut cfg = agenthost_host::HostConfig::in_dir(dir.path());
    cfg.home_dir = dir.path().join("home");
    std::fs::create_dir_all(&cfg.home_dir).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let host = agenthost_host::Host::open(cfg).unwrap();
    let connect = |principal: Principal| {
        let (tx, in_rx) = mpsc::channel::<String>(256);
        let (out_tx, rx) = mpsc::channel::<String>(1024);
        rt.spawn(serve_connection(host.clone(), principal, in_rx, out_tx));
        (tx, rx)
    };
    let next_id = std::cell::Cell::new(0u64);
    let rpc = |app: &mut model::App, tx: &mpsc::Sender<String>, rx: &mut mpsc::Receiver<String>, method: &str, params: serde_json::Value| -> Result<serde_json::Value, agenthost_proto::RpcError> {
        next_id.set(next_id.get() + 1);
        let id = json!(next_id.get());
        tx.blocking_send(Message::Request(Request::new(id.clone(), method, params)).to_json()).unwrap();
        loop {
            let line = rt.block_on(async { tokio::time::timeout(Duration::from_secs(40), rx.recv()).await }).expect("the host went quiet").expect("the connection closed");
            match Message::parse(&line).unwrap() {
                Message::Response(r) if r.id == id => return match r.error {
                    Some(e) => Err(e),
                    None => Ok(r.result.unwrap_or_default()),
                },
                Message::Notification(n) => app.apply(bridge::FromHost::Note(n)),
                _ => {}
            }
        }
    };
    let hello = json!({"protocol_version": PROTOCOL_VERSION, "client_name": "desktop-test", "client_version": "0"});

    // A paired phone is refused.
    let mut phone_app = model::init();
    let (ptx, mut prx) = connect(Principal { capabilities: agenthost_proto::methods::Capability::phone(), device_id: Some("dev_1".into()), label: "phone".into() });
    rpc(&mut phone_app, &ptx, &mut prx, m::HELLO, hello.clone()).unwrap();
    let err = rpc(&mut phone_app, &ptx, &mut prx, m::BROWSER_LIST, json!({})).unwrap_err();
    assert_eq!(err.code, agenthost_proto::jsonrpc::codes::CAPABILITY_DENIED);

    // The app on the host's own computer.
    let mut app = model::init();
    app.conn = Conn::Connected;
    app.admin = true;
    let (tx, mut rx) = connect(Principal::local());
    rpc(&mut app, &tx, &mut rx, m::HELLO, hello).unwrap();
    let listed = rpc(&mut app, &tx, &mut rx, m::BROWSER_LIST, json!({})).map_err(|e| e.message);
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::Browsers, result: listed.map_err(agenthost_proto::RpcError::internal) });
    let support = app.web.support.clone().expect("the app knows whether the host has a browser");
    app.show_panel(model::PanelTab::Browser);
    if !support.available {
        assert!(support.detail.contains("Chromium"), "{support:?}");
        return;
    }
    let ws = app.browser_ws();
    assert_eq!(ws, QUICK_WORKSPACE_ID, "with nothing open, the browser is Quick tasks'");
    let opened = rpc(&mut app, &tx, &mut rx, m::BROWSER_OPEN, json!({"workspace_id": ws, "url": "about:blank", "width": 600, "height": 500}));
    match opened {
        Ok(tab) => {
            assert!(real, "the stand-in can't have started a browser");
            app.apply(bridge::FromHost::Reply { tag: bridge::Tag::BrowserOpened, result: Ok(tab) });
            app.browser_tick();
            assert!(app.web.attached.is_some(), "the new tab is attached to");
            let t = app.browser_tab().unwrap().clone();
            assert_eq!((t.width, t.height, t.session_id), (600, 500, None));
            rpc(&mut app, &tx, &mut rx, m::BROWSER_STOP, json!({"workspace_id": ws})).unwrap();
        }
        Err(e) => {
            // It did not start: the host said why, and so does the panel.
            assert!(!real, "Chromium was asked for and did not start: {e:?}");
            assert!(e.message.contains("did not start"), "{e:?}");
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.web.browsers.contains_key(&ws) {
                let left = deadline.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "browser.changed told the app");
                if let Ok(Some(line)) = rt.block_on(async { tokio::time::timeout(left, rx.recv()).await }) {
                    if let Ok(Message::Notification(n)) = Message::parse(&line) {
                        app.apply(bridge::FromHost::Note(n));
                    }
                }
            }
            let b = &app.web.browsers[&ws];
            assert!(b.error.as_deref().is_some_and(|m| m.contains("did not start")), "{b:?}");
        }
    }
}
