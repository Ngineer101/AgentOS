use super::*;
use crate::bridge;
use crate::commands::{self, Cmd};
use crate::model::{self, Screen};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::json;

/// Opening a session, from the sidebar or as a new one starts, puts the keyboard in its
/// composer: no click needed before typing.
#[test]
fn opening_a_session_focuses_its_composer() {
    use crate::look::Look;
    let focused = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().iter().any(|e| e.key.as_deref() == Some(key) && e.focused);
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let read = |ui: &mut rune::Runtime<model::App>, f: &dyn Fn(&model::App) -> bool| {
        let r = std::rc::Rc::new(std::cell::Cell::new(false));
        let r2 = r.clone();
        ui.update_if(|s, _| {
            r2.set(f(s));
            false
        });
        r.get()
    };
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
            s.approvals.clear();
        });
        ui.frame(0.016);
        ui.frame(0.016);

        // From the sidebar, with the composer focused before, and not.
        click(&mut ui, "prompt");
        assert!(focused(&ui, "prompt"), "{look:?}: a click focuses the composer");
        click(&mut ui, "ses_3");
        assert!(read(&mut ui, &|s| s.screen == Screen::Session("ses_3".into())), "{look:?}");
        assert!(focused(&ui, "prompt"), "{look:?}: opening ses_3 focused its composer");
        click(&mut ui, "ses_2");
        assert!(focused(&ui, "prompt"), "{look:?}: opening ses_2 focused its composer");
        ui.key(rune::KeyEvent { key: rune::Key::Text("h".into()), mods: rune::Mods::default() });
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.prompt.text == "h"), "{look:?}: typing goes into the composer");
        ui.update(|s, _| s.prompt.replace_text(""));

        // A new session, once the host has made it (a moment after the sheet closed).
        click(&mut ui, "nav-new");
        assert!(ui.find("start-session").is_some(), "{look:?}: the sheet is open");
        click(&mut ui, "start-session");
        assert!(ui.find("start-session").is_none(), "{look:?}: Start closed the sheet");
        for _ in 0..30 {
            ui.frame(0.016);
        }
        // The reply comes through the bridge, so the app takes it in `poll`.
        let (fake, from_host, _to_host) = bridge::Bridge::fake();
        let new = std::rc::Rc::new(std::cell::RefCell::new(None));
        let new2 = new.clone();
        ui.update(move |s, _| {
            let mut x = s.sessions.iter().find(|x| x.session_id == "ses_3").unwrap().clone();
            x.session_id = "ses_new".into();
            x.state = SessionState::Starting;
            x.title = None;
            x.pinned_at = None;
            *new2.borrow_mut() = Some(x);
            s.bridge = Some(fake);
        });
        let new = new.borrow_mut().take().unwrap();
        from_host.send(bridge::FromHost::Reply { tag: bridge::Tag::SessionCreated, result: Ok(serde_json::to_value(&new).unwrap()) }).unwrap();
        for _ in 0..5 {
            ui.frame(0.016);
        }
        assert!(read(&mut ui, &|s| s.screen == Screen::Session("ses_new".into())), "{look:?}");
        assert!(focused(&ui, "prompt"), "{look:?}: the new session's composer has the keyboard");
        ui.key(rune::KeyEvent { key: rune::Key::Text("h".into()), mods: rune::Mods::default() });
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.prompt.text == "h"), "{look:?}: typing goes into the new session's composer");
    }
}

/// If `session.changed` (`Idle`, higher `last_seq`) arrives before the `session.create`
/// RPC reply (`Created`, lower `last_seq`), opening the created session must not regress
/// its state back to `Created`.
#[test]
fn late_session_created_reply_does_not_regress_newer_state() {
    let mut app = demo("session");
    let mut created = app.sessions[0].clone();
    created.session_id = "ses_raced".into();
    created.state = SessionState::Created;
    created.last_seq = 1;
    let mut idle = created.clone();
    idle.state = SessionState::Idle;
    idle.last_seq = 3;

    app.apply(bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification {
        jsonrpc: "2.0".into(),
        method: m::N_SESSION_CHANGED.into(),
        params: serde_json::to_value(&idle).unwrap(),
    }));
    app.apply(bridge::FromHost::Reply {
        tag: bridge::Tag::SessionCreated,
        result: Ok(serde_json::to_value(&created).unwrap()),
    });

    assert_eq!(app.screen, Screen::Session("ses_raced".into()));
    let s = app.session("ses_raced").expect("session present");
    assert_eq!(s.state, SessionState::Idle);
    assert_eq!(s.last_seq, 3);
}

/// A passage is quoted line by line, blank lines kept.
#[test]
fn a_passage_is_quoted_in_markdown() {
    assert_eq!(model::quoted("  The cache never expires.  \n"), "> The cache never expires.");
    assert_eq!(model::quoted("Step one\n\nStep two"), "> Step one\n>\n> Step two");
}

/// Selecting text in the transcript offers Reply, which quotes it in the message box with the
/// caret under it. Each reply adds to the message; only sending sends it, all in one.
#[test]
fn replying_to_selected_text_quotes_it_in_the_message_and_sends_nothing_yet() {
    use crate::look::Look;
    let info = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting);
    let read = |ui: &mut rune::Runtime<model::App>, f: &dyn Fn(&model::App) -> String| {
        let r = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let r2 = r.clone();
        ui.update_if(|s, _| {
            *r2.borrow_mut() = f(s);
            false
        });
        let v = r.borrow().clone();
        v
    };
    let tick = |ui: &mut rune::Runtime<model::App>, n: usize| {
        for _ in 0..n {
            ui.frame(0.016);
        }
    };
    let typed = |ui: &mut rune::Runtime<model::App>, s: &str| {
        for c in s.chars() {
            ui.key(rune::KeyEvent { key: rune::Key::Text(c.to_string()), mods: rune::Mods::default() });
            ui.frame(0.016);
        }
    };
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
            s.approvals.clear();
        });
        tick(&mut ui, 3);
        assert!(info(&ui, "reply-selection").is_none(), "{look:?}: no Reply without a selection");
        let vp = info(&ui, "transcript").unwrap().rect;
        // The visible lines of text in the transcript, widest first, a line or more each.
        let mut texts: Vec<_> = ui
            .elements()
            .into_iter()
            .filter(|e| e.role == "text" && e.text.as_deref().is_some_and(|t| t.len() > 40) && e.rect[2] > 200.0 && e.rect[1] > vp[1] + 40.0 && e.rect[1] + 30.0 < vp[1] + vp[3])
            // The agent's replies: their Markdown's blocks.
            .filter(|e| e.path.contains("/transcript-rows/row-ev-") && e.path.rsplit('/').next().is_some_and(|b| b.starts_with('b')))
            .collect();
        texts.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
        assert!(!texts.is_empty(), "{look:?}: a reply to select in the transcript");
        let (first, last) = (texts[0].clone(), texts[texts.len() - 1].clone());
        let pick = |ui: &mut rune::Runtime<model::App>, e: &rune::ElementInfo| {
            let (x0, y) = (e.rect[0] + 2.0, e.rect[1] + 8.0);
            ui.pointer_move(x0, y);
            ui.pointer_down(x0, y);
            ui.frame(0.016);
            for k in 1..=5 {
                ui.pointer_move(x0 + 30.0 * k as f32, y);
                ui.frame(0.016);
            }
            assert!(info(ui, "reply-selection").is_none(), "{look:?}: Reply waits for the release");
            ui.pointer_up(x0 + 150.0, y);
            ui.frame(0.016);
            ui.frame(0.016);
            let b = info(ui, "reply-selection").unwrap_or_else(|| panic!("{look:?}: Reply shows over the selection"));
            assert!(b.rect[1] + b.rect[3] <= y && b.rect[1] >= vp[1], "{look:?}: Reply is above the selected line: {:?}", b.rect);
            let (bx, by) = (b.rect[0] + b.rect[2] / 2.0, b.rect[1] + b.rect[3] / 2.0);
            ui.pointer_move(bx, by);
            ui.pointer_down(bx, by);
            ui.frame(0.016);
            ui.pointer_up(bx, by);
            tick(ui, 3);
        };
        let pending = |ui: &mut rune::Runtime<model::App>| read(ui, &|s| s.transcripts.get("ses_1").map_or(0, |t| t.pending.len()).to_string());
        let before = pending(&mut ui);
        let prompt = |ui: &mut rune::Runtime<model::App>| read(ui, &|s| s.prompt.text.clone());
        ui.update(|s, _| s.prompt.replace_text("Two things.\n"));
        pick(&mut ui, &first);
        let q1 = prompt(&mut ui);
        let p1 = q1.strip_prefix("Two things.\n\n> ").and_then(|q| q.strip_suffix("\n\n")).unwrap_or_else(|| panic!("{look:?}: the passage is quoted after the text: {q1:?}"));
        assert!(p1.len() > 3 && first.text.as_deref().unwrap().starts_with(p1), "{look:?}: the quote is the selected start of the reply: {p1:?}");
        assert!(info(&ui, "reply-selection").is_none(), "{look:?}: the selection is taken");
        assert!(info(&ui, "prompt").is_some_and(|e| e.focused), "{look:?}: the message has the keyboard");
        typed(&mut ui, "Why?");
        assert_eq!(prompt(&mut ui), format!("{q1}Why?"), "{look:?}: typing goes under the quote");

        // A second reply adds to the message; nothing has been sent.
        pick(&mut ui, &last);
        let q2 = prompt(&mut ui);
        let p2 = q2.strip_prefix(&format!("{q1}Why?\n\n> ")).and_then(|q| q.strip_suffix("\n\n")).unwrap_or_else(|| panic!("{look:?}: the second passage is quoted under the first reply: {q2:?}"));
        typed(&mut ui, "And this.");
        assert_eq!(pending(&mut ui), before, "{look:?}: replying sends nothing");

        // Sending sends it all, once.
        ui.key(rune::KeyEvent { key: rune::Key::Enter, mods: rune::Mods::default() });
        tick(&mut ui, 2);
        assert_eq!(pending(&mut ui), (before.parse::<usize>().unwrap() + 1).to_string(), "{look:?}: one message");
        let sent = read(&mut ui, &|s| s.transcripts["ses_1"].pending.last().map(|p| p.payload["text"].as_str().unwrap_or("").to_string()).unwrap_or_default());
        assert_eq!(sent, format!("Two things.\n\n> {p1}\n\nWhy?\n\n> {p2}\n\nAnd this."), "{look:?}");
        assert_eq!(prompt(&mut ui), "", "{look:?}");
    }
}

/// A press on the note box's padding, not just on its text, puts the keyboard in the note.
#[test]
fn a_press_anywhere_on_the_note_box_focuses_the_note() {
    use crate::look::Look;
    let focused = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().iter().any(|e| e.key.as_deref() == Some(key) && e.focused);
    // Left, top, right, bottom.
    let rect = |ui: &rune::Runtime<model::App>, key: &str| {
        let [x, y, w, h] = ui.elements().iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
        [x, y, x + w, y + h]
    };
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1200.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "notes").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let (b, p) = (rect(&ui, "note-field"), rect(&ui, "note-text"));
        assert!(p[0] - b[0] >= 8.0 && p[1] - b[1] >= 6.0, "{look:?}: the box has padding around the text: {b:?} {p:?}");
        let spots = [
            ("the top left corner's padding", b[0] + 3.0, b[1] + 3.0),
            ("the padding left of the text", b[0] + 3.0, (p[1] + p[3]) / 2.0),
            ("the padding above the text", (b[0] + b[2]) / 2.0, b[1] + 2.0),
            ("the right edge beside the text", b[2] - 3.0, (p[1] + p[3]) / 2.0),
            ("the bottom edge", (b[0] + b[2]) / 2.0, b[3] - 2.0),
        ];
        for (what, x, y) in spots {
            ui.update(|s, tx| {
                s.note_edit.focused = false;
                tx.blur();
            });
            ui.frame(0.016);
            ui.frame(0.016);
            assert!(!focused(&ui, "note-text"), "{look:?}: nothing has focus before the press on {what}");
            ui.pointer_down(x, y);
            ui.frame(0.016);
            assert!(focused(&ui, "note-text"), "{look:?}: a press on {what} focuses the note as it goes down");
            ui.pointer_up(x, y);
            ui.frame(0.016);
            let before = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
            let b2 = before.clone();
            ui.update(move |s, _| *b2.borrow_mut() = s.note_edit.text.clone());
            ui.key(rune::KeyEvent { key: rune::Key::Text("h".into()), mods: rune::Mods::default() });
            ui.frame(0.016);
            let typed = std::rc::Rc::new(std::cell::Cell::new(false));
            let (t2, b3) = (typed.clone(), before.clone());
            ui.update(move |s, _| {
                let was = b3.borrow().clone();
                t2.set(s.note_edit.text.len() == was.len() + 1 && s.note_edit.text.contains('h'));
                s.note_edit.replace_text(was);
            });
            assert!(typed.get(), "{look:?}: typing after a press on {what} goes into the note");
        }
    }
}

/// A press anywhere on the composer's box that no button takes (its padding, the gaps in the
/// row of controls) puts the keyboard in the message, as the button goes down.
#[test]
fn a_press_anywhere_on_the_composer_box_focuses_the_message() {
    use crate::look::Look;
    let focused = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().iter().any(|e| e.key.as_deref() == Some(key) && e.focused);
    // Left, top, right, bottom.
    let rect = |ui: &rune::Runtime<model::App>, key: &str| {
        let [x, y, w, h] = ui.elements().iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
        [x, y, x + w, y + h]
    };
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
            s.approvals.clear();
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let (b, p, send) = (rect(&ui, "composer-box"), rect(&ui, "prompt"), rect(&ui, "send"));
        assert!(p[0] - b[0] >= 8.0 && p[1] - b[1] >= 8.0, "{look:?}: the box has padding around the text: {b:?} {p:?}");
        let mid_y = (send[1] + send[3]) / 2.0;
        let spots = [
            ("the top left corner's padding", b[0] + 3.0, b[1] + 3.0),
            ("the padding left of the text", b[0] + 3.0, (p[1] + p[3]) / 2.0),
            ("the padding above the text", (b[0] + b[2]) / 2.0, b[1] + 2.0),
            ("the right edge beside the text", b[2] - 3.0, (p[1] + p[3]) / 2.0),
            ("the gap in the row of controls", (b[0] + b[2]) / 2.0, mid_y),
            ("the bottom edge", (b[0] + b[2]) / 2.0, b[3] - 2.0),
        ];
        for (what, x, y) in spots {
            ui.update(|s, tx| {
                s.prompt.focused = false;
                tx.blur();
            });
            ui.frame(0.016);
            ui.frame(0.016);
            assert!(!focused(&ui, "prompt"), "{look:?}: nothing has focus before the press on {what}");
            ui.pointer_down(x, y);
            ui.frame(0.016);
            assert!(focused(&ui, "prompt"), "{look:?}: a press on {what} focuses the message as it goes down");
            ui.pointer_up(x, y);
            ui.frame(0.016);
            ui.key(rune::KeyEvent { key: rune::Key::Text("h".into()), mods: rune::Mods::default() });
            ui.frame(0.016);
            let typed = std::rc::Rc::new(std::cell::Cell::new(false));
            let typed2 = typed.clone();
            ui.update(move |s, _| {
                typed2.set(s.prompt.text == "h");
                s.prompt.replace_text("");
            });
            assert!(typed.get(), "{look:?}: typing after a press on {what} goes into the message");
            // A second press there, with the message focused, leaves the keyboard where it is.
            ui.pointer_down(x, y);
            ui.frame(0.016);
            ui.pointer_up(x, y);
            ui.frame(0.016);
            assert!(focused(&ui, "prompt"), "{look:?}: a press on {what} keeps the message focused");
        }
        // The buttons inside keep their own presses: the box isn't one itself.
        let roles: Vec<_> = ui.elements().into_iter().filter(|e| matches!(e.key.as_deref(), Some("composer-box" | "send"))).map(|e| (e.key.unwrap(), e.role)).collect();
        assert!(roles.contains(&("composer-box".to_string(), "textbox")) && roles.contains(&("send".to_string(), "button")), "{look:?}: {roles:?}");
        let centre = |ui: &rune::Runtime<model::App>, key: &str| {
            let r = rect(ui, key);
            ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0)
        };
        let click = |ui: &mut rune::Runtime<model::App>, (x, y): (f32, f32)| {
            ui.pointer_down(x, y);
            ui.frame(0.016);
            ui.pointer_up(x, y);
            ui.frame(0.016);
            ui.frame(0.016);
        };
        let state = |ui: &mut rune::Runtime<model::App>, f: fn(&model::App) -> bool| {
            let r = std::rc::Rc::new(std::cell::Cell::new(false));
            let r2 = r.clone();
            ui.update_if(move |s, _| {
                r2.set(f(s));
                false
            });
            r.get()
        };
        for key in ["attach", "mic", "model-chip", "send"] {
            let (x, y) = centre(&ui, key);
            let at = ui.element_at(x, y);
            let path = at.as_ref().map(|p| p.path().to_string()).unwrap_or_default();
            assert!(path.contains(&format!("/{key}")), "{look:?}: a press on {key} lands on it, not the box: {path}");
        }
        // Attach opens the file picker.
        assert!(ui.file_dialog().is_none(), "{look:?}");
        let at = centre(&ui, "attach");
        click(&mut ui, at);
        assert!(ui.file_dialog().is_some(), "{look:?}: Attach opens the file picker");
        ui.resolve_file_dialog(None).unwrap();
        ui.frame(0.016);
        // The microphone answers: it records, or a toast says why it can't here.
        ui.update(|s, _| {
            s.toasts.clear();
            s.ask_voice_download = false;
        });
        assert!(state(&mut ui, |s| matches!(s.mic, model::Mic::Idle)), "{look:?}");
        let at = centre(&ui, "mic");
        click(&mut ui, at);
        assert!(state(&mut ui, |s| !s.toasts.is_empty() || s.ask_voice_download || !matches!(s.mic, model::Mic::Idle)), "{look:?}: the microphone button ran");
        ui.update(|s, _| {
            s.mic_cancel();
            s.toasts.clear();
            s.ask_voice_download = false;
        });
        ui.frame(0.016);
        // The model chip opens its menu.
        assert!(state(&mut ui, |s| s.menu.is_none()), "{look:?}");
        let at = centre(&ui, "model-chip");
        click(&mut ui, at);
        assert!(state(&mut ui, |s| s.menu == Some(model::Menu::Model)), "{look:?}: the model chip opens its menu");
    }
}

/// A session's pull request icon says where it stands: green open, purple merged, red
/// closed without merging, grey before the host has looked; the tooltip says it in words.
#[test]
fn pull_request_icons_follow_their_state() {
    use crate::look::{Look, Theme};
    for look in [Look::Mac, Look::Gnome] {
        let t = Theme::new(look);
        assert_eq!(crate::view::pr_color(&t, Some(PullRequestState::Open)), t.ok);
        assert_eq!(crate::view::pr_color(&t, Some(PullRequestState::Merged)), t.pr);
        assert_eq!(crate::view::pr_color(&t, Some(PullRequestState::Closed)), t.danger);
        assert_eq!(crate::view::pr_color(&t, None), t.text2);
    }
    let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "sidebar").unwrap().1;
    ui.update(move |s, _| f(s));
    ui.frame(0.016);
    ui.frame(0.016);
    let help = |id: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(id)).and_then(|e| e.label).unwrap_or_default();
    assert!(help("ses_s5").contains("Pull request #25, merged"), "{}", help("ses_s5"));
    assert!(help("ses_s6").contains("Pull request #26, closed"), "{}", help("ses_s6"));
    assert!(help("ses_3").contains("Pull request #48483, open"), "{}", help("ses_3"));
}

/// Stopping a turn is the composer's stop button (and ⌘. / Ctrl+.), not the toolbar's nor
/// the session menu's.
#[test]
fn no_stop_button_in_the_toolbar_or_the_session_menu() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session-menu").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
            // ses_1 working, so a stop would be on offer.
            let x = s.sessions.iter_mut().find(|x| x.session_id == "ses_1").unwrap();
            x.state = SessionState::Running;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("stop-turn").is_none(), "{look:?}: the toolbar has no stop button");
        assert!(ui.find("session-menu").is_some(), "{look:?}");
        let labels: Vec<String> = ui.elements().into_iter().filter_map(|e| e.label.or(e.text)).collect();
        assert!(labels.iter().any(|l| l == "Show Session Folder"), "{look:?}: the menu is open: {labels:?}");
        assert!(!labels.iter().any(|l| l.contains("Stop the Turn") && l != "Stop the Turn"), "{look:?}: {labels:?}");
        // The composer's send button is the one stop left.
        let send = ui.elements().into_iter().find(|e| e.key.as_deref() == Some("send")).unwrap();
        assert_eq!(send.label.as_deref(), Some("Stop the Turn"), "{look:?}");
        assert_eq!(labels.iter().filter(|l| l.contains("Stop the Turn")).count(), 1, "{look:?}: only the composer's: {labels:?}");
    }
}

/// An attached image shows a small picture of itself in its chip, so two pasted images can
/// be told apart; other files keep the file mark.
#[test]
fn attached_images_show_a_picture_in_the_composer() {
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "composer-paste").unwrap().1;
    // Decoded off the UI thread; waited for here, as the app's waker would redraw.
    let decoded = |s: &mut model::App| {
        for f in s.files.values().flatten() {
            if let Some(img) = &f.preview {
                let _ = img.wait();
            }
        }
    };
    ui.update(move |s, _| {
        f(s);
        decoded(s);
    });
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.find("file-preview-1").is_some() && ui.find("file-preview-2").is_some(), "both pasted images show a picture");
    let rect = |key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
    let (pic, chip) = (rect("file-preview-1"), rect("file-1"));
    assert!(pic[2] <= 56.0 && pic[3] <= 32.0 && pic[2] >= 12.0 && pic[3] >= 12.0, "{pic:?}");
    assert!(pic[0] >= chip[0] && pic[1] >= chip[1] && pic[1] + pic[3] <= chip[1] + chip[3], "{pic:?} in {chip:?}");

    // Pasting makes one too; a picked text file doesn't.
    ui.update(|s, _| {
        s.info.as_mut().unwrap().protocol_version = 7;
        s.files.clear();
        s.attach_bytes(crate::brand::APP_ICON_PNG.to_vec(), "image/png");
        s.attach(&[std::path::PathBuf::from("Cargo.toml")]);
        decoded(s);
    });
    let ids: Vec<u64> = {
        let r = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let r2 = r.clone();
        ui.update_if(move |s, _| {
            *r2.borrow_mut() = s.files.get("ses_1").unwrap().iter().map(|f| f.local_id).collect();
            false
        });
        let v = r.borrow().clone();
        v
    };
    assert_eq!(ids.len(), 2);
    ui.frame(0.016);
    assert!(ui.find(&format!("file-preview-{}", ids[0])).is_some(), "the pasted image shows a picture");
    assert!(ui.find(&format!("file-{}", ids[1])).is_some());
    assert!(ui.find(&format!("file-preview-{}", ids[1])).is_none(), "a text file has no picture");
}

/// H1: a push approval says where the remote really points, because a
/// repository's own git settings can send an approved "push to origin"
/// somewhere else. An approval that carries no resolved URL (an older host,
/// or a tool where it doesn't apply) shows no such line.
#[test]
fn a_push_approval_shows_where_the_remote_really_points() {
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
    for look in [Look::Mac, Look::Gnome] {
        let ui = open("push-approval", look);
        assert!(ui.find("approve").is_some(), "{look:?}: no approval on screen");
        assert!(
            ui.find("approval-url").is_some(),
            "{look:?}: the push approval must show the remote's resolved URL"
        );
        // Installing a tool has no remote, so there is nothing to resolve.
        let ui = open("install-approval", look);
        assert!(ui.find("approve").is_some(), "{look:?}: no approval on screen");
        assert!(ui.find("approval-url").is_none(), "{look:?}: nothing to show there");
    }
}

/// The sandbox asking to reach a host: Allow (this session), Deny, and
/// Always Allow, which also adds the host to the workspace. A host refused
/// earlier offers the same choice after the fact, until it is allowed.
#[test]
fn a_network_question_offers_this_session_or_the_workspace() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "network-approval").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        for k in ["approve", "deny", "approve-always"] {
            assert!(ui.find(k).is_some(), "{look:?}: no {k}");
        }
        // The earlier refusal of index.crates.io in the same transcript.
        assert!(ui.find("allow-session").is_some(), "{look:?}: the blocked card offers this session");

        let (x, y) = ui.find("approve-always").unwrap();
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
        let left = std::rc::Rc::new(std::cell::Cell::new(usize::MAX));
        let l2 = left.clone();
        ui.update(move |s, _| l2.set(s.approvals.len()));
        assert_eq!(left.get(), 0, "{look:?}: answered");
        assert!(ui.find("approve").is_none(), "{look:?}: the card is gone");

        // Once the session may reach a host, its refusal says so.
        ui.update(|s, _| {
            for sess in s.sessions.iter_mut() {
                sess.allowed_hosts = vec!["index.crates.io:443".into()];
            }
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("allow-session").is_none(), "{look:?}: already allowed");
    }
}

/// A paired (non-admin) desktop may allow a host for this session, or answer an
/// approval once, but never sees buttons that call admin-only workspace or
/// built-in policy RPCs.
#[test]
fn a_paired_desktop_hides_always_allow_buttons() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "network-approval").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.admin = false;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("approve").is_some(), "{look:?}: Allow stays available");
        assert!(ui.find("deny").is_some(), "{look:?}: Deny stays available");
        assert!(ui.find("approve-always").is_none(), "{look:?}: Always Allow in workspace is admin-only");
        assert!(ui.find("allow-session").is_some(), "{look:?}: This Session stays available on blocked rows");
        let els = ui.elements();
        assert!(!els.iter().any(|e| e.text.as_deref().is_some_and(|x| x.starts_with("Allow for"))), "{look:?}: Allow for workspace is admin-only");

        for scene in ["pr-approval", "command-approval"] {
            let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
            ui.update(move |s, _| {
                f(s);
                s.look = look;
                s.admin = false;
            });
            ui.frame(0.016);
            ui.frame(0.016);
            assert!(ui.find("approve").is_some(), "{look:?} {scene}: approve stays available");
            assert!(ui.find("deny").is_some(), "{look:?} {scene}: deny stays available");
            assert!(ui.find("approve-always").is_none(), "{look:?} {scene}: Always Allow is admin-only");
        }
    }
}

/// Settings fill the window: their sidebar in the sessions' place and the page in the rest,
/// a list page's list in a second sidebar beside the chosen one, narrower in a small window.
/// Back, Escape and the Settings key give the window back as it was.
#[test]
fn settings_take_the_window_and_give_it_back() {
    use crate::look::Look;
    use crate::model::Tab;
    use rune::{Key, KeyEvent, Mods};
    let open = |scene: &'static str, look: Look, size: (f32, f32)| {
        let mut ui = crate::app_offline().headless_runtime(size, rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.screen = Screen::Session("ses_1".into());
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        ui
    };
    let rect = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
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
    let escape = |ui: &mut rune::Runtime<model::App>| {
        ui.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let shown = ["settings-sidebar", "settings-back", "settings-pages", "tab-general", "tab-agents", "tab-workspaces", "tab-connectors", "tab-devices", "tab-archived", "host-line", "settings", "settings-toolbar", "settings-title", "settings-body"];
    let gone = ["sidebar", "session-list", "main", "toolbar", "panel", "settings-layer"];
    for look in [Look::Mac, Look::Gnome] {
        let side_w = crate::settings::SIDEBAR_W;
        let list_w = if look.mac() { 264.0 } else { 280.0 };
        let mut ui = open("settings-connectors", look, (1280.0, 800.0));
        for k in shown {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        for k in gone {
            assert!(ui.find(k).is_none(), "{look:?}: {k} should not be on screen");
        }
        // The sidebar keeps the session sidebar's place; the page has the rest.
        let (side, pane) = (rect(&ui, "settings-sidebar"), rect(&ui, "settings"));
        assert_eq!(side, [0.0, 0.0, side_w, 800.0], "{look:?}");
        assert_eq!((pane[0], pane[0] + pane[2], pane[3]), (side_w, 1280.0, 800.0), "{look:?}: {pane:?}");
        // The connectors are a second sidebar, as tall as the window, beside the chosen one.
        let (list, name) = (rect(&ui, "source-list"), rect(&ui, "conn-name"));
        assert_eq!(list, [side_w, 0.0, list_w, 800.0], "{look:?}");
        assert!(name[0] >= list[0] + list[2] && name[1] < list[1] + list[3], "{look:?}: the detail is beside the list: {name:?} {list:?}");
        // The rows are the pages.
        click(&mut ui, "tab-devices");
        assert!(read(&mut ui, &|s| s.settings == Some(Tab::Devices)), "{look:?}");
        assert!(ui.find("devices").is_some() && ui.find("connectors").is_none(), "{look:?}: the page follows the row");
        // Escape gives the window back as it was: the sessions, and the one that was open.
        escape(&mut ui);
        assert!(read(&mut ui, &|s| s.settings.is_none() && s.screen == Screen::Session("ses_1".into())), "{look:?}: Escape leaves Settings");
        for k in ["sidebar", "session-list", "main", "toolbar"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is back");
        }
        assert!(ui.find("settings-sidebar").is_none() && ui.find("settings").is_none(), "{look:?}");
        // The Settings key opens them, and leaves them.
        ui.update(|s, tx| commands::run(s, Cmd::Settings, tx));
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.settings == Some(Tab::General)), "{look:?}");
        ui.update(|s, tx| commands::run(s, Cmd::Settings, tx));
        ui.frame(0.016);
        assert!(read(&mut ui, &|s| s.settings.is_none()), "{look:?}: the key leaves Settings too");
        // And so does Back.
        ui.update(|s, tx| commands::run(s, Cmd::Settings, tx));
        ui.frame(0.016);
        ui.frame(0.016);
        click(&mut ui, "settings-back");
        assert!(read(&mut ui, &|s| s.settings.is_none() && s.screen == Screen::Session("ses_1".into())), "{look:?}: Back leaves Settings");

        // Pairing is a sheet over the whole window. Escape puts it away first, then Settings.
        let mut ui = open("pairing", look, (1280.0, 800.0));
        let (layer, sheet) = (rect(&ui, "pair-layer"), rect(&ui, "pairing"));
        assert_eq!(layer, [0.0, 0.0, 1280.0, 800.0], "{look:?}");
        assert!(((sheet[0] + sheet[2] / 2.0) - 640.0).abs() < 1.0, "{look:?}: the sheet is centred in the window: {sheet:?}");
        assert!(ui.find("settings-sidebar").is_some(), "{look:?}");
        escape(&mut ui);
        assert!(read(&mut ui, &|s| s.pairing.is_none() && s.settings == Some(Tab::Devices)), "{look:?}: Escape closes the sheet, not Settings");
        assert!(ui.find("pair-layer").is_none(), "{look:?}");
        escape(&mut ui);
        assert!(read(&mut ui, &|s| s.settings.is_none()), "{look:?}");

        // The smallest window: the list narrows, and stays beside the chosen one.
        for (scene, row, detail) in [("settings-connectors", "conn-con_gh", "conn-name"), ("settings-workspaces", "ws-ws_relay", "workspaces")] {
            let ui = open(scene, look, (760.0, 520.0));
            let (side, pane) = (rect(&ui, "settings-sidebar"), rect(&ui, "settings"));
            assert_eq!((side[2], pane[0], pane[2]), (220.0, 220.0, 540.0), "{look:?} {scene}");
            let (list, item, detail) = (rect(&ui, "source-list"), rect(&ui, row), rect(&ui, detail));
            assert!(list[2] == 200.0 && item[3] > 20.0 && item[0] >= list[0] && item[0] + item[2] <= list[0] + list[2], "{look:?} {scene}: the list is narrow and holds its rows: {list:?} {item:?}");
            assert!(detail[0] >= list[0] + list[2] && detail[0] + detail[2] <= 760.5, "{look:?} {scene}: the detail is beside the list, inside the window: {detail:?} {list:?}");
        }
    }
}

/// A word too long for its line (an encoded command, a hash, a URL) breaks inside the word
/// wherever a session shows text: nothing is wider than the column it is in, in either look.
#[test]
fn a_word_too_long_for_its_line_breaks_inside_the_column() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 6000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session-long-words").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let els = ui.elements();
        let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?}: {key} is not on screen"));
        // What scrolls sideways on purpose (a code block, a wide table) may be wider inside.
        let sideways: Vec<&str> = els.iter().filter(|e| e.scroll_axes[0]).map(|e| e.path.as_str()).collect();
        let (mut seen, mut wrong) = (0, vec![]);
        for (within, name) in [("transcript-rows", "the transcript"), ("composer", "the composer")] {
            let b = of(within);
            let (left, right) = (b.rect[0] - 0.5, b.rect[0] + b.rect[2] + 0.5);
            for e in els.iter().filter(|e| e.path.starts_with(&format!("{}/", b.path)) && !sideways.iter().any(|p| e.path.starts_with(&format!("{p}/")))) {
                let at = format!("{:?} at {} in {name}", e.text.as_deref().map(|t| t.chars().take(40).collect::<String>()), e.path);
                if e.rect[0] < left || e.rect[0] + e.rect[2] > right {
                    wrong.push(format!("{at} spans {}..{}, outside {left}..{right}", e.rect[0], e.rect[0] + e.rect[2]));
                }
                // Its words stay inside its own box too (unless it ends in an ellipsis on purpose).
                if let (Some(size), false) = (e.text_size, e.truncate) {
                    let room = e.rect[2] - e.inset[0] - e.inset[2];
                    if size[0] > room + 0.5 {
                        wrong.push(format!("{at}: its text is {} wide in a box with room for {room}", size[0]));
                    }
                    seen += e.text.as_deref().is_some_and(|t| t.contains(&crate::demo::LONG_WORD[..40])) as usize;
                }
            }
        }
        assert!(wrong.is_empty(), "{look:?}: wider than its column:\n{}", wrong.join("\n"));
        // The prompt, its unsent twin, the thought, the command's output, the read's path, the
        // reply's paragraph and list, the approval's lines and the message being written.
        assert!(seen >= 9, "{look:?}: only {seen} texts with the long word were checked");
    }
}

/// A workspace's extra hosts are a box of sites with a filter over it, no taller than a
/// screenful however many there are: a site with several hosts is one line until opened,
/// and "Allow *.site Instead" replaces its hosts where that allows no one else's.
#[test]
fn extra_hosts_are_grouped_by_site_in_a_box_of_fixed_height() {
    use crate::bridge::{self, ToHost};
    use crate::look::Look;
    use agenthost_proto::methods as m;
    let open = |scene: &'static str, look: Look, width: f32| {
        let mut ui = crate::app_offline().headless_runtime((width, 860.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        let (fake, _from_host, to_host) = bridge::Bridge::fake();
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.admin = true;
            s.bridge = Some(fake);
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        (ui, to_host)
    };
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        for _ in 0..4 {
            ui.frame(0.016);
        }
    };
    for look in [Look::Mac, Look::Gnome] {
        // A wide window, and the narrowest one.
        for width in [1440.0, 760.0] {
            let (mut ui, _host) = open("settings-workspaces-hosts", look, width);
            let inside = |ui: &rune::Runtime<model::App>, what: &str| {
                let els = ui.elements();
                let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?} {width}: {key} is not on screen ({what})"));
                let b = of("ws_relay-extra-hosts");
                // Everything in the box is inside it: a long name ends in an ellipsis.
                let (left, right) = (b.rect[0] - 0.5, b.rect[0] + b.rect[2] + 0.5);
                assert!(right <= width + 0.5, "{look:?} {width} ({what}): the box ends at {right}, past the window");
                for e in els.iter().filter(|e| e.path.starts_with(&format!("{}/", b.path))) {
                    assert!(e.rect[0] >= left && e.rect[0] + e.rect[2] <= right, "{look:?} {width} ({what}): {} ({:?}) spans {}..{}, outside {left}..{right}", e.path, e.text, e.rect[0], e.rect[0] + e.rect[2]);
                }
                // Seven sites with one host, and one with two (its line, and its Remove).
                assert_eq!(els.iter().filter(|e| e.path.starts_with(&format!("{}/", of("ws_relay-hosts").path)) && e.role == "button").count(), 9, "{look:?} {width} ({what})");
                assert!(of("hosts-ws_relay-tryhackme.site").rect[3] > 20.0, "{look:?} {width} ({what})");
            };
            inside(&ui, "at rest");
            // The site has its wildcard already: nothing to merge.
            assert!(ui.find("merge-ws_relay-tryhackme.site").is_none(), "{look:?} {width}");
            // Add Host… is there to press, and its field opens in the same place.
            click(&mut ui, "ws_relay-add-host");
            assert!(ui.find("ws_relay-host-field").is_some(), "{look:?} {width}: the field did not open");
            inside(&ui, "adding");
        }

        // A great many hosts: the box is as tall as twelve lines and scrolls by itself.
        let (mut ui, mut host) = open("settings-workspaces-many-hosts", look, 1440.0);
        let rect = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?}: {key} is not on screen")).rect;
        let line = if look.mac() { 30.0 } else { 38.0 };
        let list = ui.elements().into_iter().find(|e| e.key.as_deref() == Some("ws_relay-hosts")).unwrap();
        assert_eq!(list.rect[3], line * 12.0, "{look:?}: {:?}", list.rect);
        assert!(list.scroll_axes[1], "{look:?}: the hosts scroll in their box");
        assert!(rect(&ui, "ws_relay-extra-hosts")[3] < line * 12.0 + 90.0, "{look:?}: the box does not grow with its hosts");
        // The side column is beside it, not pushed under it.
        let (hosts, conn) = (rect(&ui, "ws_relay-extra-hosts"), rect(&ui, "ws_relay-con_gh"));
        assert!(conn[0] >= hosts[0] + hosts[2] && conn[1] < hosts[1], "{look:?}: {conn:?} {hosts:?}");
        // A site is one line until opened; the scene opens sentry.io.
        let count = |ui: &rune::Runtime<model::App>, word: &str| ui.elements().iter().filter(|e| e.path.starts_with(&format!("{}/", list.path)) && e.text.as_deref().is_some_and(|t| t.ends_with(word))).count();
        assert_eq!(count(&ui, ".customer.io"), 0, "{look:?}: customer.io is closed");
        assert_eq!(count(&ui, ".sentry.io"), 4, "{look:?}: sentry.io is open");
        click(&mut ui, "hosts-ws_relay-customer.io");
        assert_eq!(count(&ui, ".customer.io"), 7, "{look:?}: customer.io opened");
        click(&mut ui, "hosts-ws_relay-customer.io");
        // (Rows that leave take a moment to go.)
        for _ in 0..40 {
            ui.frame(0.016);
        }
        let open_now = std::rc::Rc::new(std::cell::Cell::new(true));
        let o2 = open_now.clone();
        ui.update_if(move |s, _| {
            o2.set(s.expanded.contains("hosts-ws_relay-customer.io"));
            false
        });
        assert!(!open_now.get(), "{look:?}: the second press closes it");
        assert_eq!(count(&ui, ".customer.io"), 0, "{look:?}: and closed");
        // Other people's hosts live under these: no wildcard is offered for them.
        for site in ["vercel-storage.com", "on.aws", "cloud.run", "amazonaws.com"] {
            assert!(ui.find(&format!("merge-ws_relay-{site}")).is_none(), "{look:?}: {site}");
        }
        // The filter narrows the box to what is typed, with its sites open.
        ui.update(|s, _| s.host_filter.replace_text("hotjar"));
        for _ in 0..4 {
            ui.frame(0.016);
        }
        assert_eq!(count(&ui, ".hotjar.com") + count(&ui, ".hotjar.io"), 4, "{look:?}");
        assert_eq!(count(&ui, ".sentry.io"), 0, "{look:?}");
        ui.update(|s, _| s.host_filter.replace_text(""));
        for _ in 0..4 {
            ui.frame(0.016);
        }
        // Allow *.customer.io Instead: one entry where the first of the seven was.
        while host.try_recv().is_ok() {}
        click(&mut ui, "merge-ws_relay-customer.io");
        let mut sent = vec![];
        while let Ok(cmd) = host.try_recv() {
            if let ToHost::Call { method, params, .. } = cmd {
                sent.push((method, params));
            }
        }
        let (_, params) = sent.iter().find(|(method, _)| *method == m::WORKSPACE_UPDATE).unwrap_or_else(|| panic!("{look:?}: nothing was sent: {sent:?}"));
        let hosts: Vec<&str> = params["network"]["custom_hosts"].as_array().unwrap().iter().map(|h| h.as_str().unwrap()).collect();
        assert_eq!(hosts.iter().filter(|h| h.ends_with("customer.io")).copied().collect::<Vec<_>>(), ["*.customer.io"], "{look:?}");
        let had = std::rc::Rc::new(std::cell::Cell::new(0));
        let h2 = had.clone();
        ui.update_if(move |s, _| {
            h2.set(s.workspace("ws_relay").map_or(0, |w| w.network.custom_hosts.len()));
            false
        });
        assert_eq!(hosts.len(), had.get() - 7 + 1, "{look:?}: the rest are as they were");
        assert_eq!(hosts[18], "*.customer.io", "{look:?}: {hosts:?}");
    }
}

/// Workspaces, Connectors and Skills: the list is a second sidebar that scrolls by itself,
/// the chosen one has a toolbar of its own, and its settings sit in a column beside the
/// long part where there is room and under it where there isn't.
#[test]
fn list_pages_have_a_second_sidebar_and_a_side_column() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look, width: f32| {
        let mut ui = crate::app_offline().headless_runtime((width, 860.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.admin = true;
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        ui
    };
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        for _ in 0..4 {
            ui.frame(0.016);
        }
    };
    for look in [Look::Mac, Look::Gnome] {
        let rect = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?}: {key} is not on screen")).rect;
        let list_w = if look.mac() { 264.0 } else { 280.0 };
        // (scene, the long part, something in the side column, a row of the list)
        let pages = [
            ("settings-connectors", "tools-con_gh", "pol-con_gh-read", "conn-con_gh"),
            ("settings-workspaces", "ws_relay-extra-hosts", "ws_relay-con_gh", "ws-ws_relay"),
            ("settings-skills", "skill-filter", "skill-filter", "skill-row-agents:pdf"),
        ];
        for (scene, main, side, item) in pages {
            let ui = open(scene, look, 1440.0);
            let els = ui.elements();
            let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?} {scene}: {key} is not on screen"));
            // The list: beside the settings sidebar, as tall as the window, scrolling alone.
            assert_eq!(of("source-list").rect, [220.0, 0.0, list_w, 860.0], "{look:?} {scene}");
            assert!(of("list-scroll").scroll_axes[1] && of("settings-body").scroll_axes[1], "{look:?} {scene}: the list and the detail each scroll");
            let (row, bar, body) = (of(item).rect, of("settings-toolbar").rect, of("settings-body").rect);
            assert!(row[0] >= 220.0 && row[0] + row[2] <= 220.0 + list_w && row[3] <= 40.0, "{look:?} {scene}: a row is one line in the list: {row:?}");
            // The chosen one: a toolbar of its own over its page, in the rest of the window.
            assert_eq!((bar[0], bar[0] + bar[2], body[0], body[0] + body[2]), (220.0 + list_w, 1440.0, 220.0 + list_w, 1440.0), "{look:?} {scene}");
            assert!(of("settings-title").rect[1] < bar[3], "{look:?} {scene}: the toolbar names what is chosen");
            if main != side {
                let (m, sd) = (of(main).rect, of(side).rect);
                assert!(sd[0] >= m[0] + m[2] && sd[1] < m[1] + m[3], "{look:?} {scene}: the side column is beside the long part: {sd:?} {m:?}");
                // Not enough room: it goes under.
                let ui = open(scene, look, 1100.0);
                let (m, sd) = (rect(&ui, main), rect(&ui, side));
                assert!(sd[1] >= m[1] + m[3] && sd[0] + sd[2] <= 1100.5, "{look:?} {scene}: the side column is under the long part at 1100: {sd:?} {m:?}");
            }
        }

        // Skills: grouped by what they need, Approve in the toolbar, where it is on beside SKILL.md.
        let mut ui = open("settings-skills", look, 1440.0);
        let bar = rect(&ui, "settings-toolbar");
        let approve = rect(&ui, "skill-approve");
        assert!(approve[1] >= bar[1] && approve[1] + approve[3] <= bar[1] + bar[3], "{look:?}: Approve is in the toolbar: {approve:?}");
        let texts: Vec<String> = ui.elements().into_iter().filter_map(|e| e.text).collect();
        for part in ["Not approved · ", "Approved · "] {
            assert!(texts.iter().any(|t| t.starts_with(part)), "{look:?}: no “{part}” part in {texts:?}");
        }
        // The filter narrows the list.
        let before = ui.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("skill-row-"))).count();
        ui.update(|s, _| s.skill_filter.replace_text("pdf"));
        for _ in 0..4 {
            ui.frame(0.016);
        }
        let after = ui.elements().iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("skill-row-"))).count();
        assert!(before > 1 && after == 1, "{look:?}: {before} rows, then {after}");

        // Connectors: Built-in tools is a row at the foot of the list, with a page of its own;
        // a connector's tools are there without opening anything, and its workspaces can be ticked.
        let mut ui = open("settings-connectors", look, 1440.0);
        for k in ["tool-search_issues", "con_gh-in-ws_relay", "conn-rename", "conn-remove", "con_gh-enabled", "tool-filter"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("builtin-tools").is_none(), "{look:?}");
        let (pin, list) = (rect(&ui, "conn-builtins"), rect(&ui, "source-list"));
        assert!(pin[1] + pin[3] > list[3] - 20.0, "{look:?}: Built-in tools is at the foot of the list: {pin:?}");
        click(&mut ui, "conn-builtins");
        assert!(ui.find("builtin-tools").is_some() && ui.find("conn-name").is_none(), "{look:?}: its page replaced the connector's");
        click(&mut ui, "conn-con_gh");
        assert!(ui.find("builtin-tools").is_none() && ui.find("conn-name").is_some(), "{look:?}");
        click(&mut ui, "conn-add");
        assert!(ui.find("add-connector").is_some() && ui.find("conn-name").is_none(), "{look:?}: Add opens the catalog search");

        // Workspaces: Project folders likewise.
        let mut ui = open("settings-workspaces", look, 1440.0);
        assert!(ui.find("project-roots").is_none() && ui.find("ws-add").is_some() && ui.find("ws-remove").is_some(), "{look:?}");
        click(&mut ui, "ws-roots");
        assert!(ui.find("project-roots").is_some() && ui.find("ws_relay-extra-hosts").is_none() && ui.find("root-add").is_some(), "{look:?}");
        click(&mut ui, "ws-ws_relay");
        assert!(ui.find("project-roots").is_none() && ui.find("ws_relay-extra-hosts").is_some(), "{look:?}");
    }
}

/// Nothing on a list page is cut off: at a wide, a middling and the smallest window, every
/// element of the page is inside the window and inside the column it belongs to, and no
/// text is wider than its box unless it ends in an ellipsis on purpose.
#[test]
fn nothing_on_a_list_page_spills_out_of_its_column() {
    use crate::look::Look;
    let scenes = [
        "settings-workspaces",
        "settings-workspaces-hosts",
        "settings-workspaces-many-hosts",
        "settings-workspace-skills",
        "settings-workspace-memory",
        "settings-connectors",
        "settings-connectors-add",
        "settings-builtins",
        "settings-skills",
        "settings-skills-approved",
        "settings-skills-changed",
    ];
    for look in [Look::Mac, Look::Gnome] {
        for scene in scenes {
            for width in [1440.0_f32, 1100.0, 760.0] {
                let mut ui = crate::app_offline().headless_runtime((width, 860.0), rune::Env::default());
                let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
                ui.update(move |s, _| {
                    f(s);
                    s.look = look;
                    s.admin = true;
                });
                for _ in 0..4 {
                    ui.frame(0.016);
                }
                let els = ui.elements();
                let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?} {scene} {width}: {key} is not on screen"));
                let mut wrong = vec![];
                for column in ["source-list", "settings-toolbar", "settings-body"] {
                    let b = of(column);
                    let (left, right) = (b.rect[0] - 0.5, (b.rect[0] + b.rect[2]).min(width) + 0.5);
                    for e in els.iter().filter(|e| e.path.starts_with(&format!("{}/", b.path))) {
                        let at = format!("{:?} at {} in {column}", e.text.as_deref().map(|t| t.chars().take(40).collect::<String>()), e.path);
                        if e.rect[0] < left || e.rect[0] + e.rect[2] > right {
                            wrong.push(format!("{at} spans {}..{}, outside {left}..{right}", e.rect[0], e.rect[0] + e.rect[2]));
                        }
                        if let (Some(size), false) = (e.text_size, e.truncate) {
                            let room = e.rect[2] - e.inset[0] - e.inset[2];
                            if size[0] > room + 0.5 {
                                wrong.push(format!("{at}: its text is {} wide in a box with room for {room}", size[0]));
                            }
                        }
                    }
                }
                assert!(wrong.is_empty(), "{look:?} {scene} at {width}:\n{}", wrong.join("\n"));
            }
        }
    }
}

/// The right panel's leading edge is a line you can see: lighter than the panes on both sides
/// of it (a tab's body can be the colour of the main pane) and drawn over the tab's body, with
/// the grip that resizes the panel on it.
#[test]
fn the_right_panels_edge_is_a_line_you_can_see() {
    use crate::look::{Look, Theme};
    for look in [Look::Mac, Look::Gnome] {
        for scene in ["terminal", "browser"] {
            let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
            let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
            ui.update(move |s, _| {
                f(s);
                s.look = look;
            });
            ui.frame(0.016);
            ui.frame(0.016);
            let els = ui.elements();
            let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{look:?} {scene}: {key} is not on screen"));
            let (panel, grip, main, edge) = (of("panel"), of("panel-grip"), of("main"), of("panel-edge"));
            // Opaque, so it looks the same whatever is under it, and lighter than the content.
            let line = edge.border_color.unwrap_or_else(|| panic!("{look:?} {scene}: the edge draws nothing"));
            let content = Theme::new(look).content;
            assert!(main.fill == content, "{look:?} {scene}: the main pane is not the content colour");
            assert!(line.a == 1.0 && line.luminance() > content.luminance() * 2.0, "{look:?} {scene}: the edge ({}) is lost against the content ({})", line.hex(), content.hex());
            // It runs down the panel's leading edge, over the tab's body (which has a fill of
            // its own, and comes first), and the grip is centred on it.
            assert!(edge.rect[0] == panel.rect[0] && edge.rect[1] == panel.rect[1] && edge.rect[3] == panel.rect[3], "{look:?} {scene}: edge {:?}, panel {:?}", edge.rect, panel.rect);
            let at = |key: &str| els.iter().position(|e| e.key.as_deref() == Some(key)).unwrap();
            let body = if scene == "terminal" { "term-body" } else { "browser-body" };
            assert!(of(body).rect[0] == panel.rect[0] && at("panel-edge") > at(body), "{look:?} {scene}: the body is drawn over the edge");
            assert!((grip.rect[0] + grip.rect[2] / 2.0 - edge.rect[0]).abs() <= 0.5 && grip.rect[3] == panel.rect[3], "{look:?} {scene}: grip {:?}, edge {:?}", grip.rect, edge.rect);
        }
    }
}

/// A blocked host reads as allowed once the workspace's extra hosts cover it, by name or by
/// a wildcard (`*.crates.io`), as the host's proxy would decide; otherwise it offers to allow it.
#[test]
fn a_blocked_host_is_allowed_once_a_wildcard_covers_it() {
    // The scene's session was refused index.crates.io:443.
    for (hosts, allowed) in [
        (vec![], false),
        (vec!["index.crates.io"], true),
        (vec!["*.crates.io"], true),
        (vec!["*.CRATES.io:443"], true),
        (vec!["*.crates.io:8443"], false),
        (vec!["crates.io", "*.index.crates.io", "*.s.io"], false),
    ] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1600.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        let list: Vec<String> = hosts.iter().map(|h| h.to_string()).collect();
        ui.update(move |s, _| {
            f(s);
            let ws = s.session("ses_1").unwrap().workspace_id.clone();
            let w = s.workspaces.iter_mut().find(|w| w.workspace_id == ws).unwrap();
            w.network = NetworkProfile { presets: vec![], custom_hosts: list.clone() };
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let els = ui.elements();
        let has = |t: &str| els.iter().any(|e| e.text.as_deref().is_some_and(|x| x.starts_with(t)));
        assert!(has("Blocked index.crates.io"), "{hosts:?}: the blocked host is not shown");
        assert_eq!(has("Allowed"), allowed, "{hosts:?}");
        assert_eq!(has("Allow for"), !allowed, "{hosts:?}");
    }
}

/// A site the browser was refused is asked about in the Browser tab, newest first: Allow adds
/// it to the workspace's network rules and reloads the page, Don't Allow keeps quiet about it
/// until you ask again, and what the rules cover (a wildcard, the open web) is never asked.
#[test]
fn the_browser_asks_before_a_site_joins_the_workspaces_rules() {
    use crate::browser::SiteAnswer;
    use crate::look::Look;
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let says = |ui: &rune::Runtime<model::App>, key: &str, what: &str| {
        let els = ui.elements();
        let Some(bar) = els.iter().find(|e| e.key.as_deref() == Some(key)) else { return false };
        els.iter().any(|e| e.path.starts_with(&format!("{}/", bar.path)) && e.text.as_deref().is_some_and(|t| t.contains(what)))
    };
    let blocked = |ui: &mut rune::Runtime<model::App>, hosts: &[&str]| {
        let hosts: Vec<String> = hosts.iter().map(|h| h.to_string()).collect();
        ui.update(move |s, _| {
            let mut b = s.web.browsers["ws_relay"].clone();
            b.blocked = hosts.clone();
            s.browser_changed(b);
        });
        ui.frame(0.016);
        ui.frame(0.016);
    };
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "browser").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        // The scene's browser was refused fonts.gstatic.com: asked about under the address bar,
        // inside the panel.
        for k in ["browser-ask", "browser-allow", "browser-deny"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(says(&ui, "browser-ask", "fonts.gstatic.com") && ui.find("browser-declined").is_none(), "{look:?}");
        let els = ui.elements();
        let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap().rect;
        let (ask, panel, bar, view) = (of("browser-ask"), of("panel"), of("browser-bar"), of("browser-view"));
        assert!(ask[0] >= panel[0] && ask[0] + ask[2] <= panel[0] + panel[2] + 0.5 && ask[1] >= bar[1] + bar[3] - 0.5 && ask[1] + ask[3] <= view[1] + 0.5, "{look:?}: ask {ask:?}, bar {bar:?}, view {view:?}");
        for k in ["browser-allow", "browser-deny"] {
            let b = of(k);
            assert!(b[0] >= ask[0] && b[0] + b[2] <= ask[0] + ask[2] + 0.5, "{look:?}: {k} {b:?} is outside the bar {ask:?}");
        }

        // Don't Allow: nothing is sent, and the site waits quietly until Ask Again.
        click(&mut ui, "browser-deny");
        assert!(ui.find("browser-ask").is_none() && says(&ui, "browser-declined", "fonts.gstatic.com"), "{look:?}");
        ui.update(|s, _| assert!(s.web.calls.is_empty() && s.web.answers["ws_relay"]["fonts.gstatic.com"] == SiteAnswer::Declined));
        click(&mut ui, "browser-ask-again");
        assert!(says(&ui, "browser-ask", "fonts.gstatic.com") && ui.find("browser-declined").is_none(), "{look:?}");

        // Another site is refused: the newest is asked about first, and the bar says one more waits.
        blocked(&mut ui, &["cdn.example.com:8443", "fonts.gstatic.com"]);
        assert!(says(&ui, "browser-ask", "cdn.example.com:8443") && says(&ui, "browser-ask", "1 more"), "{look:?}");

        // Allow: the host adds it to the workspace's rules, and the next site is asked about.
        click(&mut ui, "browser-allow");
        ui.update(|s, _| {
            assert_eq!(s.web.calls, vec![(m::WORKSPACE_UPDATE, json!({"workspace_id": "ws_relay", "add_custom_host": "cdn.example.com:8443"}))]);
            assert!(s.web.answers["ws_relay"]["cdn.example.com:8443"] == SiteAnswer::Allowing);
        });
        assert!(says(&ui, "browser-ask", "fonts.gstatic.com") && !says(&ui, "browser-ask", "more"), "{look:?}");
        // The host's answer is the workspace with its new rule: the page on show is reloaded.
        ui.update(|s, _| {
            let mut w = s.workspace("ws_relay").unwrap().clone();
            w.network.custom_hosts.push("cdn.example.com:8443".into());
            s.apply(bridge::FromHost::Reply { tag: bridge::Tag::BrowserSiteAllowed { workspace_id: "ws_relay".into(), host: "cdn.example.com:8443".into() }, result: Ok(serde_json::to_value(&w).unwrap()) });
            assert!(s.workspace("ws_relay").unwrap().network.names("cdn.example.com", 8443));
            assert_eq!(s.web.calls.last().unwrap(), &(m::BROWSER_NAVIGATE, json!({"tab_id": "tab_agent", "action": "reload"})));
            assert!(!s.web.answers.get("ws_relay").is_some_and(|a| a.contains_key("cdn.example.com:8443")));
        });
        ui.frame(0.016);
        assert!(says(&ui, "browser-ask", "fonts.gstatic.com"), "{look:?}");

        // The host refuses: the reason is shown and the site is asked about again.
        click(&mut ui, "browser-allow");
        assert!(ui.find("browser-ask").is_none(), "{look:?}: nothing else waits while it is being allowed");
        ui.update(|s, _| {
            let refused = agenthost_proto::jsonrpc::RpcError { code: -32602, message: "no such workspace".into(), data: None };
            s.apply(bridge::FromHost::Reply { tag: bridge::Tag::BrowserSiteAllowed { workspace_id: "ws_relay".into(), host: "fonts.gstatic.com".into() }, result: Err(refused) });
            assert_eq!(s.error.take().as_deref(), Some("Could not allow fonts.gstatic.com: no such workspace"));
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(says(&ui, "browser-ask", "fonts.gstatic.com"), "{look:?}");

        // What the rules cover is never asked about: a wildcard, then the open web.
        let rules = |ui: &mut rune::Runtime<model::App>, presets: Vec<NetworkPreset>, hosts: &[&str]| {
            let hosts: Vec<String> = hosts.iter().map(|h| h.to_string()).collect();
            ui.update(move |s, _| s.workspaces.iter_mut().find(|w| w.workspace_id == "ws_relay").unwrap().network = NetworkProfile { presets: presets.clone(), custom_hosts: hosts.clone() });
            ui.frame(0.016);
            ui.frame(0.016);
        };
        rules(&mut ui, vec![], &["*.gstatic.com", "*.example.com:8443"]);
        assert!(ui.find("browser-ask").is_none() && ui.find("browser-declined").is_none(), "{look:?}: a wildcard covers them");
        rules(&mut ui, vec![], &["*.gstatic.com", "*.example.com"]);
        assert!(ui.find("browser-ask").is_none(), "{look:?}: any port");
        rules(&mut ui, vec![], &["gstatic.com"]);
        assert!(says(&ui, "browser-ask", "cdn.example.com:8443"), "{look:?}: the name alone covers neither");
        rules(&mut ui, vec![NetworkPreset::Web], &[]);
        assert!(ui.find("browser-ask").is_none(), "{look:?}: the open web covers them");

        // With the panel closed, a newly refused site says so in a toast whose button opens the
        // Browser tab; with the tab on screen the bar is enough.
        rules(&mut ui, vec![], &[]);
        ui.update(|s, _| {
            let before = s.toasts.len();
            let mut b = s.web.browsers["ws_relay"].clone();
            b.blocked.insert(0, "seen.example.org".into());
            s.browser_changed(b.clone());
            assert_eq!(s.toasts.len(), before, "the bar is on screen");
            s.panel_open = false;
            b.blocked.insert(0, "new.example.org".into());
            s.browser_changed(b.clone());
            let t = s.toasts.last().unwrap().clone();
            assert!(t.text.contains("new.example.org") && !t.text.contains("seen.example.org") && t.action == Some(model::ToastAction::ShowBrowser), "{t:?}");
            // Told once, not on every change.
            s.browser_changed(b);
            assert_eq!(s.toasts.len(), before + 1);
        });
        ui.update(|s, tx| {
            let id = s.toasts.last().unwrap().id;
            s.toast_action(id, tx);
            assert!(s.panel_shown() == Some(model::PanelTab::Browser));
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(says(&ui, "browser-ask", "new.example.org"), "{look:?}");
    }
}

/// A reply's code block has a Copy button that puts its code on the clipboard and says so, and
/// a table wider than the column scrolls sideways in its own viewport with a strip under it for
/// its scroll bar, while the rest of the reply stays in the column. In both looks, and in a
/// narrow window too.
#[test]
fn a_reply_copies_its_code_and_scrolls_a_wide_table() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        for width in [1280.0, 820.0] {
            let mut ui = crate::app_offline().headless_runtime((width, 1400.0), rune::Env::default());
            let clipboard = rune::clipboard::memory();
            ui.use_clipboard(&clipboard);
            let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session-markdown").unwrap().1;
            ui.update(move |s, _| {
                f(s);
                s.look = look;
            });
            for _ in 0..3 {
                ui.frame(0.016);
            }
            let els = ui.elements();
            let at = format!("{look:?} {width}");
            let column = els.iter().find(|e| e.key.as_deref() == Some("transcript-rows")).unwrap_or_else(|| panic!("{at}: no transcript"));
            let (left, right) = (column.rect[0] - 0.5, column.rect[0] + column.rect[2] + 0.5);
            // The table scrolls inside a viewport no wider than the column, and its rows are wider.
            let reply = els.iter().find(|e| e.key.as_deref() == Some("ev-3")).unwrap_or_else(|| panic!("{at}: no reply"));
            let sideways: Vec<_> = els.iter().filter(|e| e.scroll_axes[0] && e.path.starts_with(&format!("{}/", reply.path))).collect();
            let table = sideways.iter().find(|v| els.iter().any(|e| e.path.starts_with(&format!("{}/", v.path)) && e.text.as_deref().is_some_and(|t| t.contains("resume_keeps_the_worktree")))).unwrap_or_else(|| panic!("{at}: the table doesn't scroll sideways"));
            assert!(table.rect[0] >= left && table.rect[0] + table.rect[2] <= right, "{at}: the table's viewport {:?} is outside the column {left}..{right}", table.rect);
            let widest = els.iter().filter(|e| e.path.starts_with(&format!("{}/", table.path))).map(|e| e.rect[0] + e.rect[2]).fold(0.0_f32, f32::max);
            assert!(widest > table.rect[0] + table.rect[2] + 1.0, "{at}: the table fits ({widest} in {:?}), so this tests nothing", table.rect);
            // Its overlay scroll bar sits along the bottom edge of the table, inside its width.
            let area = table.path.rsplit_once('/').unwrap().0;
            let bar = els.iter().find(|e| e.path == format!("{area}/scroll-bar")).unwrap_or_else(|| panic!("{at}: no scroll bar on the table"));
            let table_bottom = table.rect[1] + table.rect[3];
            let bar_bottom = bar.rect[1] + bar.rect[3];
            assert!(
                bar.rect[0] >= table.rect[0] - 0.5
                    && bar.rect[0] + bar.rect[2] <= table.rect[0] + table.rect[2] + 0.5
                    && (bar_bottom - table_bottom).abs() <= 0.5
                    && bar.rect[3] >= 7.5,
                "{at}: the bar {:?} isn't along the bottom of the table {:?}",
                bar.rect,
                table.rect
            );
            // The code block's Copy button sits in its top right corner, inside the column.
            let copy = els.iter().find(|e| e.path.starts_with(&format!("{}/", reply.path)) && e.key.as_deref() == Some("copy")).unwrap_or_else(|| panic!("{at}: no Copy button on the code block"));
            let block = els.iter().find(|e| copy.path.strip_suffix("/copy") == Some(e.path.as_str())).unwrap();
            assert_eq!((copy.role, copy.label.as_deref()), ("button", Some("Copy code")), "{at}");
            assert!((block.rect[0] + block.rect[2] - (copy.rect[0] + copy.rect[2]) - 6.0).abs() < 1.0 && (copy.rect[1] - block.rect[1] - 6.0).abs() < 1.0, "{at}: the button {:?} isn't in the top right of {:?}", copy.rect, block.rect);
            assert!(copy.rect[0] + copy.rect[2] <= right, "{at}: the button is outside the column");
            let (x, y) = (copy.rect[0] + copy.rect[2] / 2.0, copy.rect[1] + copy.rect[3] / 2.0);
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.016);
            assert_eq!(clipboard.text().as_deref().map(|s| s.as_str()), Some(crate::demo::MARKDOWN_CODE), "{at}");
            let r = std::rc::Rc::new(std::cell::RefCell::new(None));
            let r2 = r.clone();
            ui.update_if(move |s, _| {
                *r2.borrow_mut() = s.notice.clone().or_else(|| s.toasts.last().map(|t| t.text.clone()));
                false
            });
            assert_eq!(r.borrow().as_deref(), Some("Copied code"), "{at}");
        }
    }
}

/// The host hears when you are at the app (its window in front, input in the last few
/// minutes), so it keeps notifications off your phone meanwhile: once per change, and again
/// each minute while it holds.
#[test]
fn the_host_hears_while_you_are_at_the_app() {
    use crate::model::{PRESENCE_IDLE, PRESENCE_REPEAT};
    use agenthost_proto::methods::CLIENT_PRESENCE;
    use std::time::{Duration, Instant};
    let mut app = demo("agent-files");
    let (fake, _from_host, mut to_host) = bridge::Bridge::fake();
    app.bridge = Some(fake);
    app.conn = model::Conn::Connected;
    let mut told = move || {
        let mut all = vec![];
        while let Ok(cmd) = to_host.try_recv() {
            if let bridge::ToHost::Call { method, params, tag } = cmd {
                if method == CLIENT_PRESENCE {
                    assert_eq!(tag, bridge::Tag::Quiet, "an older host's refusal is not shown");
                    all.push(params["active"].as_bool().unwrap());
                }
            }
        }
        all
    };
    let t0 = Instant::now();
    let s = Duration::from_secs;

    // Open behind another window, or in front and untouched: not here, and nothing to say.
    app.tell_presence(Some(t0), t0);
    app.window_focused = true;
    app.tell_presence(None, t0);
    assert_eq!(told(), [] as [bool; 0]);
    // In front and in use: said once, then once a minute.
    app.tell_presence(Some(t0), t0);
    app.tell_presence(Some(t0), t0 + s(30));
    assert_eq!(told(), [true]);
    app.tell_presence(Some(t0 + s(50)), t0 + PRESENCE_REPEAT);
    assert_eq!(told(), [true]);
    // No input for a few minutes: you have walked away.
    let quiet = t0 + s(50) + PRESENCE_IDLE;
    app.tell_presence(Some(t0 + s(50)), quiet - s(1));
    assert_eq!(told(), [true], "still here, a minute on");
    app.tell_presence(Some(t0 + s(50)), quiet);
    app.tell_presence(Some(t0 + s(50)), quiet + s(600));
    assert_eq!(told(), [false]);
    // Back, then to another window.
    app.tell_presence(Some(quiet + s(700)), quiet + s(700));
    app.window_focused = false;
    app.tell_presence(Some(quiet + s(700)), quiet + s(701));
    assert_eq!(told(), [true, false]);
    // A new connection knows nothing: it is told again.
    app.window_focused = true;
    app.tell_presence(Some(quiet + s(702)), quiet + s(702));
    assert_eq!(told(), [true]);
    app.conn = model::Conn::Connecting;
    app.tell_presence(Some(quiet + s(703)), quiet + s(703));
    app.conn = model::Conn::Connected;
    app.tell_presence(Some(quiet + s(704)), quiet + s(704));
    assert_eq!(told(), [true]);

    // The window's own focus is what counts.
    let mut ui = crate::app_offline().headless_runtime((1180.0, 760.0), rune::Env::default());
    let front = |ui: &mut rune::Runtime<model::App>| {
        ui.frame(0.016);
        let seen = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen2 = seen.clone();
        ui.update(move |s, _| seen2.set(s.window_focused));
        seen.get()
    };
    assert!(!front(&mut ui));
    ui.window_focus(true);
    assert!(front(&mut ui));
    ui.window_focus(false);
    assert!(!front(&mut ui));
}

/// Messages sent while the agent works. Behind a running turn they show under its work,
/// marked Queued, and can be edited or removed; held back after a turn that failed, Send Now
/// sends them; after Stop they read Not sent and can be sent again.
#[test]
fn queued_messages_can_be_changed_held_ones_sent_and_dropped_ones_sent_again() {
    use crate::look::Look;
    use agenthost_proto::methods as m;
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let calls = |to_host: &mut tokio::sync::mpsc::UnboundedReceiver<bridge::ToHost>| {
        let mut out = vec![];
        while let Ok(cmd) = to_host.try_recv() {
            if let bridge::ToHost::Call { tag, method, params } = cmd {
                out.push((tag, method, params));
            }
        }
        out
    };
    let start = |scene: &str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        let (fake, from_host, to_host) = bridge::Bridge::fake();
        let seq = std::rc::Rc::new(std::cell::Cell::new(0));
        let seq2 = seq.clone();
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.bridge = Some(fake);
            seq2.set(s.transcripts["ses_1"].last_seq);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        (ui, from_host, to_host, seq.get())
    };
    let y = |ui: &mut rune::Runtime<model::App>, key: &str| ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen")).1;
    for look in [Look::Mac, Look::Gnome] {
        // Queued: the scene's last five events are the answered message, its turn, the
        // reply, and the two that wait.
        let (mut ui, from_host, mut to_host, last) = start("session-queue", look);
        let (first, b, c) = (last - 4, last - 1, last);
        for k in [format!("ev-{first}"), format!("ev-{b}"), format!("ev-{c}"), format!("queued-edit-{b}"), format!("queued-remove-{b}"), format!("queued-edit-{c}"), format!("queued-remove-{c}")] {
            assert!(ui.find(&k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("queue-resume").is_none(), "{look:?}: nothing is held back");
        // In order, under the turn they wait behind.
        let reply = y(&mut ui, &format!("ev-{}", first + 2));
        assert!(y(&mut ui, &format!("ev-{first}")) < reply && reply < y(&mut ui, &format!("ev-{b}")) && y(&mut ui, &format!("ev-{b}")) < y(&mut ui, &format!("ev-{c}")), "{look:?}");

        click(&mut ui, &format!("queued-remove-{b}"));
        let sent = calls(&mut to_host);
        assert_eq!(sent.len(), 1, "{look:?}: {sent:?}");
        assert_eq!((sent[0].1, &sent[0].2), (m::SESSION_PROMPT_REMOVE, &serde_json::json!({"session_id": "ses_1", "prompt_seq": b})), "{look:?}");
        // The host says it is out of the queue: it goes from the transcript.
        let note = |params: serde_json::Value| bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: m::N_EVENT.into(), params });
        from_host.send(note(serde_json::json!({"session_id": "ses_1", "seq": last + 1, "type": "prompt.dropped", "payload": {"prompt_seq": b, "prompt_id": "x", "reason": "removed"}, "ts": 0}))).unwrap();
        for _ in 0..3 {
            ui.frame(0.016);
        }
        assert!(ui.find(&format!("ev-{b}")).is_none() && ui.find(&format!("ev-{c}")).is_some(), "{look:?}: the removed message still shows");

        // Edit takes it out of the queue too, and then its words are in the composer.
        click(&mut ui, &format!("queued-edit-{c}"));
        let mut sent = calls(&mut to_host);
        assert_eq!(sent.len(), 1, "{look:?}: {sent:?}");
        let (tag, method, params) = sent.remove(0);
        assert_eq!((method, params), (m::SESSION_PROMPT_REMOVE, serde_json::json!({"session_id": "ses_1", "prompt_seq": c})), "{look:?}");
        from_host.send(bridge::FromHost::Reply { tag, result: Ok(serde_json::json!({"ok": true})) }).unwrap();
        from_host.send(note(serde_json::json!({"session_id": "ses_1", "seq": last + 2, "type": "prompt.dropped", "payload": {"prompt_seq": c, "prompt_id": "y", "reason": "removed"}, "ts": 0}))).unwrap();
        for _ in 0..3 {
            ui.frame(0.016);
        }
        let text = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let t2 = text.clone();
        ui.update_if(move |s, _| {
            *t2.borrow_mut() = s.prompt.text.clone();
            false
        });
        assert_eq!(*text.borrow(), "And tell me how long CI took.", "{look:?}");
        assert!(ui.find(&format!("ev-{c}")).is_none(), "{look:?}");

        // Held back: Send Now, and no "Working…" while nothing is with the agent.
        let (mut ui, _from_host, mut to_host, last) = start("session-queue-held", look);
        let (b, c) = (last - 2, last - 1);
        for k in ["queue-held".to_string(), "queue-resume".to_string(), format!("queued-edit-{b}"), format!("queued-remove-{c}")] {
            assert!(ui.find(&k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("working").is_none(), "{look:?}: it says Working… while held back");
        click(&mut ui, "queue-resume");
        let sent = calls(&mut to_host);
        assert_eq!(sent.len(), 1, "{look:?}: {sent:?}");
        assert_eq!((sent[0].1, &sent[0].2), (m::SESSION_QUEUE_RESUME, &serde_json::json!({"session_id": "ses_1"})), "{look:?}");

        // Stopped: not sent, where the turn was stopped; Send Again sends its words anew.
        let (mut ui, _from_host, mut to_host, last) = start("session-queue-stopped", look);
        let (end, b, c) = (last - 2, last - 4, last - 3);
        for k in [format!("ev-{b}"), format!("ev-{c}"), format!("send-again-{b}"), format!("send-again-{c}")] {
            assert!(ui.find(&k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find(&format!("queued-edit-{b}")).is_none() && ui.find("queue-resume").is_none() && ui.find("working").is_none(), "{look:?}");
        assert!(y(&mut ui, &format!("ev-{end}")) < y(&mut ui, &format!("ev-{b}")), "{look:?}: a dropped message shows after the turn that was stopped");
        click(&mut ui, &format!("send-again-{c}"));
        let sent = calls(&mut to_host);
        assert_eq!(sent.len(), 1, "{look:?}: {sent:?}");
        assert_eq!(sent[0].1, m::SESSION_PROMPT, "{look:?}");
        assert_eq!((&sent[0].2["session_id"], &sent[0].2["text"]), (&serde_json::json!("ses_1"), &serde_json::json!("And tell me how long CI took.")), "{look:?}");
        assert!(ui.find("working").is_some(), "{look:?}: the message sent again is on its way");
    }
}

/// What the log says of each message: only those a new host tracks move from where they
/// were recorded.
#[test]
fn prompt_fates_follow_the_log() {
    use model::PromptFates;
    let ev = |seq: i64, kind: EventType, payload: serde_json::Value| Event { session_id: "s".into(), seq, kind, payload, ts: 0 };
    let said = |seq: i64, tracked: bool| ev(seq, EventType::Prompt, if tracked { serde_json::json!({"text": "t", "tracked": true}) } else { serde_json::json!({"text": "t"}) });
    let began = |seq: i64, p: i64| ev(seq, EventType::SessionState, serde_json::json!({"state": "running", "prompt_seq": p}));
    let dropped = |seq: i64, p: i64, why: &str| ev(seq, EventType::PromptDropped, serde_json::json!({"prompt_seq": p, "reason": why}));
    let events = vec![
        said(1, false),
        began(2, 1),
        said(3, true),
        began(4, 3),
        said(5, true),
        said(6, true),
        said(7, true),
        dropped(8, 5, "stopped"),
        dropped(9, 6, "removed"),
        ev(10, EventType::SessionState, serde_json::json!({"state": "running"})),
    ];
    let f = PromptFates::of(&events);
    assert!(!f.tracked(&events[0]) && f.tracked(&events[2]) && !f.tracked(&events[1]));
    assert!(f.begun_by(&events[1]).is_none(), "an untracked message stays where it was recorded");
    assert_eq!(f.begun_by(&events[3]).map(|e| e.seq), Some(3));
    assert!(f.begun_by(&events[9]).is_none(), "back to running after an approval names no message");
    assert_eq!(f.not_sent_by(&events[7]).map(|(e, again)| (e.seq, again)), Some((5, true)));
    assert!(f.not_sent_by(&events[8]).is_none(), "a message taken back is gone");
    assert_eq!(f.waiting().iter().map(|e| e.seq).collect::<Vec<_>>(), vec![7]);
    // Once another turn has begun, sending the dropped one again is no longer on offer.
    let mut later = events.clone();
    later.push(began(11, 7));
    let f = PromptFates::of(&later);
    assert_eq!(f.not_sent_by(&later[7]).map(|(e, again)| (e.seq, again)), Some((5, false)));
    assert!(f.waiting().is_empty());
}

/// Allow All in the Browser tab's bar: every site waiting joins the workspace's rules with one
/// reload after the last, and what the page is refused next is allowed without asking, until
/// the tab leaves that site or you press Stop.
#[test]
fn allow_all_allows_what_a_page_asks_for_until_it_leaves_the_site() {
    use crate::browser::{page_host, SiteAnswer};
    assert_eq!(page_host("https://Vercel.com/login?next=/a").as_deref(), Some("vercel.com"));
    assert_eq!(page_host("http://user@host.example:8080/x").as_deref(), Some("host.example"));
    assert_eq!((page_host("about:blank"), page_host("https://")), (None, None));
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let changed = |ui: &mut rune::Runtime<model::App>, blocked: &[&str], url: Option<&str>| {
        let (hosts, url): (Vec<String>, Option<String>) = (blocked.iter().map(|h| h.to_string()).collect(), url.map(str::to_string));
        ui.update(move |s, _| {
            let mut b = s.web.browsers["ws_relay"].clone();
            b.blocked = hosts.clone();
            if let Some(u) = &url {
                b.tabs.iter_mut().find(|t| t.tab_id == "tab_agent").unwrap().url = u.clone();
            }
            s.browser_changed(b);
        });
        ui.frame(0.016);
        ui.frame(0.016);
    };
    // The host's answer to an Allow: the workspace with the new rule.
    let answer = |ui: &mut rune::Runtime<model::App>, host: &str| {
        let host = host.to_string();
        ui.update(move |s, _| {
            let mut w = s.workspace("ws_relay").unwrap().clone();
            w.network.custom_hosts.push(host.clone());
            s.apply(bridge::FromHost::Reply { tag: bridge::Tag::BrowserSiteAllowed { workspace_id: "ws_relay".into(), host: host.clone() }, result: Ok(serde_json::to_value(&w).unwrap()) });
        });
        ui.frame(0.016);
    };
    let allows = |s: &model::App| s.web.calls.iter().filter(|(m, _)| *m == m::WORKSPACE_UPDATE).map(|(_, p)| p["add_custom_host"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let reloads = |s: &model::App| s.web.calls.iter().filter(|(m, _)| *m == m::BROWSER_NAVIGATE).count();

    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "browser").unwrap().1;
    ui.update(move |s, _| f(s));
    ui.frame(0.016);
    ui.frame(0.016);
    changed(&mut ui, &["cdn.example.com", "fonts.gstatic.com"], None);
    // The bar's three buttons all fit in it.
    let els = ui.elements();
    let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
    let ask = of("browser-ask");
    for k in ["browser-deny", "browser-allow-all", "browser-allow"] {
        let b = of(k);
        assert!(b[0] >= ask[0] && b[0] + b[2] <= ask[0] + ask[2] + 0.5, "{k} {b:?} is outside the bar {ask:?}");
    }
    assert!(ui.find("browser-allowing-all").is_none());

    // Allow All: both at once, nothing left to ask, and the panel says what is going on.
    click(&mut ui, "browser-allow-all");
    ui.update(|s, _| {
        assert_eq!(allows(s), ["cdn.example.com", "fonts.gstatic.com"]);
        assert!(s.web.answers["ws_relay"].values().all(|v| *v == SiteAnswer::Allowing));
        assert_eq!(s.browser_allowing_all("ws_relay"), Some("staging.relay.example.com"));
    });
    assert!(ui.find("browser-ask").is_none() && ui.find("browser-allowing-all").is_some());
    // One reload, after the last of them is allowed.
    answer(&mut ui, "cdn.example.com");
    ui.update(|s, _| assert_eq!(reloads(s), 0));
    answer(&mut ui, "fonts.gstatic.com");
    ui.update(|s, _| assert_eq!(reloads(s), 1));

    // The reloaded page gets further and is refused something new: allowed without asking.
    changed(&mut ui, &["accounts.example.org"], None);
    ui.update(|s, _| assert_eq!(allows(s).last().map(String::as_str), Some("accounts.example.org")));
    assert!(ui.find("browser-ask").is_none());
    answer(&mut ui, "accounts.example.org");
    ui.update(|s, _| assert_eq!(reloads(s), 2));

    // Another page of the same site: still allowing. Another site: it asks again.
    changed(&mut ui, &[], Some("https://staging.relay.example.com/login"));
    assert!(ui.find("browser-allowing-all").is_some());
    changed(&mut ui, &["tracker.example.net"], Some("https://elsewhere.example.net/"));
    ui.update(|s, _| {
        assert_eq!(allows(s).len(), 3, "nothing allowed for another site");
        assert!(s.web.allow_all.is_empty());
    });
    assert!(ui.find("browser-allowing-all").is_none() && ui.find("browser-ask").is_some());

    // Stop ends it too.
    click(&mut ui, "browser-allow-all");
    assert!(ui.find("browser-allowing-all").is_some());
    click(&mut ui, "browser-allow-all-stop");
    assert!(ui.find("browser-allowing-all").is_none());
    changed(&mut ui, &["late.example.net"], None);
    ui.update(|s, _| assert_eq!(allows(s).len(), 4, "only the one that was waiting when Allow All was pressed"));
    assert!(ui.find("browser-ask").is_some());
}

/// Open in a Window: the workspace's browser goes to a window on the computer (for a passkey
/// prompt, which no tab's picture can show), the panel says so and can close it, and the page
/// that was showing opens here again once that window is closed.
#[test]
fn the_browser_goes_to_a_window_and_the_page_comes_back() {
    let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "browser").unwrap().1;
    ui.update(move |s, _| f(s));
    ui.frame(0.016);
    ui.frame(0.016);
    // The button sits in the panel's footer, inside it.
    let els = ui.elements();
    let of = |key: &str| els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{key} is not on screen")).rect;
    let (foot, b) = (of("browser-foot"), of("browser-window"));
    assert!(b[0] >= foot[0] && b[0] + b[2] <= foot[0] + foot[2] + 0.5 && b[2] > 20.0, "{b:?} in {foot:?}");

    let _wayland_env = EnvGuard::new(vec![("WAYLAND_DISPLAY", "wayland-test".into())]);
    click(&mut ui, "browser-window");
    ui.update(|s, _| {
        let (method, p) = s.web.calls.last().unwrap().clone();
        assert_eq!(method, m::BROWSER_WINDOW);
        assert_eq!((p["workspace_id"].as_str(), p["url"].as_str()), (Some("ws_relay"), Some("https://staging.relay.example.com/settings")));
        // Where this app's windows show, and nothing else of its environment.
        assert_eq!(p["env"]["WAYLAND_DISPLAY"], "wayland-test");
        assert!(p["env"].as_object().unwrap().keys().all(|k| agenthost_proto::BROWSER_WINDOW_ENV.contains(&k.as_str())), "{p}");
        // The host's word: the browser is a window now, with no tabs here.
        let mut b = s.web.browsers["ws_relay"].clone();
        (b.window, b.running, b.tabs, b.blocked) = (true, false, vec![], vec![]);
        s.browser_changed(b);
    });
    ui.frame(0.016);
    ui.frame(0.016);
    let said = ui.elements().iter().filter_map(|e| e.text.clone()).collect::<Vec<_>>().join(" ");
    assert!(said.contains("open in a window of its own") && said.contains("passkey"), "{said}");
    assert!(ui.find("browser-view").is_none());

    // Close it from here: the host is asked to; when it says the window is gone, the page
    // that was showing is opened again.
    click(&mut ui, "browser-window-close");
    ui.update(|s, _| {
        assert_eq!(s.web.calls.last().unwrap(), &(m::BROWSER_STOP, json!({"workspace_id": "ws_relay"})));
        assert!(!s.web.opening);
        let mut b = s.web.browsers["ws_relay"].clone();
        b.window = false;
        s.browser_changed(b);
        assert!(s.web.opening && s.web.reopen.is_empty(), "the page is on its way back");
    });
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.find("browser-window-close").is_none());
}

/// When a page in the embedded headless browser calls WebAuthn (passkey / security key), the
/// Browser panel surfaces a banner offering to open that page in a real browser window.
/// Dismissing hides it until the page prompts again or navigates to a new page.
#[test]
fn passkey_prompt_surfaces_open_in_window_banner() {
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "browser").unwrap().1;
    ui.update(move |s, _| f(s));
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.find("browser-passkey").is_none(), "no banner before a passkey request");

    // Host reports an active WebAuthn prompt on the visible tab.
    let set_prompt = |ui: &mut rune::Runtime<model::App>, count: u64| {
        ui.update(move |s, _| {
            let mut b = s.web.browsers["ws_relay"].clone();
            let chosen = s.web.chosen["ws_relay"].clone();
            b.tabs.iter_mut().find(|t| t.tab_id == chosen).unwrap().passkey_prompt = count;
            s.browser_changed(b);
        });
        ui.frame(0.016);
        ui.frame(0.016);
    };
    set_prompt(&mut ui, 1);
    assert!(ui.find("browser-passkey").is_some());
    assert!(ui.find("browser-passkey-open").is_some());
    assert!(ui.find("browser-passkey-dismiss").is_some());

    // Dismissing hides it for count 1, but a second passkey attempt on the same page shows it again.
    click(&mut ui, "browser-passkey-dismiss");
    assert!(ui.find("browser-passkey").is_none());
    set_prompt(&mut ui, 2);
    assert!(ui.find("browser-passkey").is_some());

    // Navigating away resets passkey_prompt to 0 and clears dismissal, so a later prompt (1) shows again.
    click(&mut ui, "browser-passkey-dismiss");
    assert!(ui.find("browser-passkey").is_none());
    set_prompt(&mut ui, 0);
    set_prompt(&mut ui, 1);
    assert!(ui.find("browser-passkey").is_some());

    // Clicking "Open in Window" on the banner invokes browser.window with the tab's URL.
    click(&mut ui, "browser-passkey-open");
    ui.update(|s, _| {
        let (method, p) = s.web.calls.last().unwrap().clone();
        assert_eq!(method, m::BROWSER_WINDOW);
        assert_eq!((p["workspace_id"].as_str(), p["url"].as_str()), (Some("ws_relay"), Some("https://staging.relay.example.com/settings")));
    });
}

/// A local page opens by its path: the address field takes a path (or "~/…", or a file:
/// address), asks the host for the files address, and shows the path again once it is open.
#[test]
fn a_local_file_opens_by_its_path() {
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "browser").unwrap().1;
    ui.update(move |s, _| f(s));
    ui.frame(0.016);
    ui.update(|s, _| {
        assert_eq!(agenthost_proto::browser_url("/home/lin/site/index.html").unwrap(), "http://files.localhost/home/lin/site/index.html");
        s.error = None;
        s.notice = None;
        s.web.url = rune::TextEdit::new("file:///home/lin/My%20Site/index.html");
        s.browser_go();
        assert!(s.notice.is_none() && s.error.is_none(), "{:?} {:?}", s.notice, s.error);
        // The host's word that the tab is there now: the field shows the path.
        let mut b = s.web.browsers["ws_relay"].clone();
        b.tabs.iter_mut().find(|t| t.tab_id == "tab_agent").unwrap().url = "http://files.localhost/home/lin/My%20Site/index.html".into();
        s.browser_changed(b);
        s.web.url.focused = false;
        s.browser_tick();
        assert_eq!(s.web.url.text, "/home/lin/My Site/index.html");
        // Still no other scheme.
        s.web.url = rune::TextEdit::new("chrome://settings");
        s.browser_go();
        assert!(s.notice.take().is_some_and(|n| n.contains("only web addresses")));
    });
}

/// Settings › Skills, and a workspace's skills: the pages lay out in both looks, and each
/// control sends the host what it says. Nothing is approved before it has been shown.
#[test]
fn skills_settings_lay_out_and_say_what_they_do() {
    use crate::bridge::{self, Tag, ToHost};
    use crate::look::Look;
    use agenthost_proto::methods as m;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 2000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        let (fake, _from_host, to_host) = bridge::Bridge::fake();
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            s.admin = true;
            s.bridge = Some(fake);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        (ui, to_host)
    };
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{key} is not on screen"));
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
    };
    // What the app has asked the host for since this was last read.
    let sent = |to_host: &mut tokio::sync::mpsc::UnboundedReceiver<ToHost>| {
        let mut out = vec![];
        while let Ok(cmd) = to_host.try_recv() {
            if let ToHost::Call { tag, method, params } = cmd {
                out.push((tag, method, params));
            }
        }
        out
    };
    for look in [Look::Mac, Look::Gnome] {
        // Not approved: its warnings, files and SKILL.md are there to read, and Approve
        // sends the hash of exactly that.
        let (mut ui, mut host) = open("settings-skills", look);
        for k in ["tab-skills", "skill-row-agents:pdf", "skill-row-agents:seo-audit", "skill-agents:pdf", "skill-approve"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("skill-revoke").is_none(), "{look:?}: nothing to revoke before approval");
        sent(&mut host);
        click(&mut ui, "skill-approve");
        let calls = sent(&mut host);
        assert_eq!(calls.len(), 1, "{look:?}: {calls:?}");
        assert_eq!((calls[0].1, &calls[0].2), (m::SKILL_APPROVE, &serde_json::json!({"skill_id": "agents:pdf", "hash": "9f2c"})));

        // Picking another skill asks the host what it holds, and Approve waits for that.
        click(&mut ui, "skill-row-agents:react-best-practices");
        let calls = sent(&mut host);
        assert!(calls.iter().any(|c| c.0 == Tag::SkillContents("agents:react-best-practices".into()) && c.1 == m::SKILL_READ), "{look:?}: {calls:?}");
        assert!(ui.find("skill-approve").is_none(), "{look:?}: Approve Change is dimmed until the skill has been read");
        assert!(ui.find("skill-revoke").is_some(), "{look:?}");

        // Approved: where it is on, and the way back.
        let (mut ui, mut host) = open("settings-skills-approved", look);
        for k in ["skill-agents:seo-audit", "agents:seo-audit-everywhere", "agents:seo-audit-in-ws_relay", "agents:seo-audit-in-ws_notes", "skill-revoke"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        sent(&mut host);
        click(&mut ui, "agents:seo-audit-in-ws_notes");
        let calls = sent(&mut host);
        assert_eq!((calls[0].1, &calls[0].2), (m::WORKSPACE_UPDATE, &serde_json::json!({"workspace_id": "ws_notes", "skills": ["agents:seo-audit"]})), "{look:?}");
        click(&mut ui, "agents:seo-audit-in-ws_relay");
        let calls = sent(&mut host);
        assert_eq!(calls[0].2, serde_json::json!({"workspace_id": "ws_relay", "skills": ["agents:react-best-practices"]}), "{look:?}: turning it off keeps the others");
        click(&mut ui, "agents:seo-audit-everywhere");
        let calls = sent(&mut host);
        assert_eq!((calls[0].1, &calls[0].2), (m::SKILL_UPDATE, &serde_json::json!({"skill_id": "agents:seo-audit", "everywhere": true})), "{look:?}");
        click(&mut ui, "skill-revoke");
        let calls = sent(&mut host);
        assert_eq!((calls[0].1, &calls[0].2), (m::SKILL_REVOKE, &serde_json::json!({"skill_id": "agents:seo-audit"})), "{look:?}");

        // A workspace: its project's own skills, and the approved ones (not the unapproved).
        let (mut ui, mut host) = open("settings-workspace-skills", look);
        for k in ["ws_relay-project-skills", "ws_relay-agents:seo-audit", "ws_relay-agents:copywriting", "ws_relay-agents:react-best-practices"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("ws_relay-agents:pdf").is_none(), "{look:?}: a skill that isn't approved can't be turned on");
        sent(&mut host);
        click(&mut ui, "ws_relay-project-skills");
        let calls = sent(&mut host);
        assert_eq!((calls[0].1, &calls[0].2), (m::WORKSPACE_UPDATE, &serde_json::json!({"workspace_id": "ws_relay", "project_skills": false})), "{look:?}");
        click(&mut ui, "ws_relay-agents:seo-audit");
        let calls = sent(&mut host);
        assert_eq!(calls[0].2, serde_json::json!({"workspace_id": "ws_relay", "skills": ["agents:react-best-practices"]}), "{look:?}");
    }

    // A host from before skills: no page for them, and nothing in a workspace's settings.
    let (ui, _host) = open("settings-connectors", Look::Mac);
    assert!(ui.find("tab-connectors").is_some() && ui.find("tab-skills").is_none());
    let (mut ui, _host) = open("settings-workspace-skills", Look::Mac);
    ui.update(|s, _| s.info.as_mut().unwrap().protocol_version = 15);
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.find("ws_relay-project-skills").is_none() && ui.find("tab-skills").is_none());
}

