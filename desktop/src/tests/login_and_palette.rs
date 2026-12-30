use super::*;
use crate::bridge;
use crate::commands::{self, Cmd};
use crate::model::{self, Screen};
use agenthost_proto::*;
use std::time::Instant;

// ---- signing an agent in -------------------------------------------------------------------

fn agent_login(state: AgentLoginState, message: Option<&str>) -> AgentLogin {
    AgentLogin {
        login_id: "login_1".into(),
        agent: AgentKind::Claude,
        profile_id: "prof_work".into(),
        state,
        url: Some("https://claude.com/cai/oauth/authorize?code=true".into()),
        wants_code: true,
        answer: AgentLoginAnswer::Code,
        message: message.map(String::from),
        started_at: 1,
    }
}

/// OpenCode signs in with an API key from its dashboard: the field is a
/// secret, and a turn that failed for want of a login offers Sign In.
#[test]
fn opencode_signs_in_with_a_hidden_api_key_and_a_failed_turn_offers_it() {
    use crate::look::Look;
    let mut app = demo("settings-agents");
    let key = AgentLogin { agent: AgentKind::Opencode, profile_id: "opencode".into(), url: Some("https://opencode.ai/auth".into()), answer: AgentLoginAnswer::ApiKey, ..agent_login(AgentLoginState::Waiting, None) };
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::AgentLogin, result: Ok(serde_json::to_value(&key).unwrap()) });
    assert!(app.login_code.is_secure(), "an API key is typed as dots");
    app.cancel_agent_login();
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::AgentLogin, result: Ok(serde_json::to_value(agent_login(AgentLoginState::Waiting, None)).unwrap()) });
    assert!(!app.login_code.is_secure(), "a page's code is shown");

    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            let sid = s.transcripts.keys().find(|k| s.sessions.iter().any(|x| &x.session_id == *k)).unwrap().clone();
            s.approvals.clear();
            s.screen = Screen::Session(sid.clone());
            let t = s.transcripts.get_mut(&sid).unwrap();
            let seq = t.events.last().map(|e| e.seq + 1).unwrap_or(1);
            t.events.push(Event { session_id: sid, seq, kind: EventType::TurnEnd, payload: serde_json::json!({"stop_reason": "error", "error": "Authentication required: provider authentication required", "sign_in": true}), ts: 1 });
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        let (x, y) = ui.find("turn-sign-in").unwrap_or_else(|| panic!("{look:?}: no Sign In under the failed turn"));
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        let tab = std::rc::Rc::new(std::cell::Cell::new(None));
        let t2 = tab.clone();
        ui.update(move |s, _| t2.set(s.settings));
        assert_eq!(tab.get(), Some(model::Tab::Agents), "{look:?}: Sign In opens the Agents page, where the sign-in shows");
    }
}

/// A session that failed for want of a login says so where the message box was, with
/// Sign In when the app can do it and the host's command when it can't. Any other
/// failure keeps its plain reason and offers no sign-in.
#[test]
fn a_session_failed_for_want_of_a_login_offers_sign_in() {
    use crate::look::Look;
    let scene = |look: Look, detail: Option<serde_json::Value>| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "failed").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            if let Some(info) = s.info.as_mut() {
                info.protocol_version = PROTOCOL_VERSION;
            }
            let sid = "ses_5".to_string();
            if let Some(mut payload) = detail.clone() {
                payload["state"] = "failed".into();
                payload["reason"] = "not logged in".into();
                s.sessions.iter_mut().find(|x| x.session_id == sid).unwrap().state_reason = Some("not logged in".into());
                let t = s.transcripts.entry(sid.clone()).or_default();
                let seq = t.events.last().map(|e| e.seq + 1).unwrap_or(1);
                t.events.push(Event { session_id: sid, seq, kind: EventType::SessionState, payload, ts: 1 });
            }
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        ui
    };
    let said = |ui: &rune::Runtime<model::App>, what: &str| ui.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(what)));
    for look in [Look::Mac, Look::Gnome] {
        // The app can sign it in.
        let mut ui = scene(look, Some(serde_json::json!({"fix": "codex login", "sign_in": true})));
        assert!(said(&ui, "Codex is signed out"), "{look:?}: the failure names the login");
        let (x, y) = ui.find("failed-sign-in").unwrap_or_else(|| panic!("{look:?}: no Sign In on the failed session"));
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        let tab = std::rc::Rc::new(std::cell::Cell::new(None));
        let t2 = tab.clone();
        ui.update(move |s, _| t2.set(s.settings));
        assert_eq!(tab.get(), Some(model::Tab::Agents), "{look:?}: Sign In opens the Agents page");

        // Only the host can: its command, and no button.
        let ui = scene(look, Some(serde_json::json!({"fix": "codex login", "sign_in": false})));
        assert!(said(&ui, "Codex is signed out") && said(&ui, "Run `codex login` on the host"), "{look:?}");
        assert!(ui.find("failed-sign-in").is_none(), "{look:?}");

        // Not a login failure (not installed has a fix too, but no `sign_in`).
        let ui = scene(look, Some(serde_json::json!({"fix": "npm i -g @openai/codex"})));
        assert!(said(&ui, "The session failed") && !said(&ui, "signed out"), "{look:?}");
        assert!(ui.find("failed-sign-in").is_none(), "{look:?}");
        let ui = scene(look, None);
        assert!(said(&ui, "The session failed") && ui.find("failed-sign-in").is_none(), "{look:?}");
    }
}

/// Repeated identical session failures collapse instead of stacking walls of red text:
/// while the session is failed, the trailing failure lives once in the unified bottom
/// card (with its repeat count, human-friendly summary, expandable raw details and
/// Resume action), dropped prompts hide Send Again, and after resuming the historical
/// failure collapses into a single transcript card.
#[test]
fn repeated_session_failures_collapse_and_unify_with_details() {
    use crate::look::Look;
    let raw_reason = "the session's worktree /home/u/.local/share/agenthost-worktrees/ses_5 is not usable: git rev-parse failed: fatal: gitfile does not point to a valid repository: /home/u/.local/share/agenthost-worktrees/ses_5/.git";
    let said = |ui: &rune::Runtime<model::App>, what: &str| ui.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(what)));
    let count_said = |ui: &rune::Runtime<model::App>, what: &str| ui.elements().iter().filter(|e| e.text.as_deref().is_some_and(|t| t.contains(what))).count();

    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "failed").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
            if let Some(info) = s.info.as_mut() {
                info.protocol_version = PROTOCOL_VERSION;
            }
            let sid = "ses_5".to_string();
            let sess = s.sessions.iter_mut().find(|x| x.session_id == sid).unwrap();
            sess.state = SessionState::Failed;
            sess.state_reason = Some(raw_reason.into());
            sess.acp_session_id = Some("acp_5".into());
            let t = s.transcripts.entry(sid.clone()).or_default();
            t.events = vec![
                Event { session_id: sid.clone(), seq: 1, kind: EventType::Prompt, payload: serde_json::json!({"text": "what release script?", "tracked": true}), ts: 10 },
                Event { session_id: sid.clone(), seq: 2, kind: EventType::PromptDropped, payload: serde_json::json!({"prompt_seq": 1, "reason": "ended"}), ts: 11 },
            ];
            let mut seq = 3;
            for attempt in 0..6 {
                if attempt > 0 {
                    t.events.push(Event { session_id: sid.clone(), seq, kind: EventType::SessionState, payload: serde_json::json!({"state": "starting", "reason": "resuming"}), ts: 20 + seq });
                    seq += 1;
                }
                t.events.push(Event { session_id: sid.clone(), seq, kind: EventType::SessionState, payload: serde_json::json!({"state": "failed", "reason": raw_reason}), ts: 20 + seq });
                seq += 1;
            }
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }

        // Only ONE failure surface is shown (the unified footer card), never 6 transcript copies.
        assert!(said(&ui, "The session failed"), "{look:?}: missing failure card title");
        assert!(said(&ui, "Failed 6 times"), "{look:?}: missing collapsed repeat count");
        assert!(said(&ui, "git worktree is damaged"), "{look:?}: missing human-readable summary");
        assert_eq!(count_said(&ui, "Session failed"), 0, "{look:?}: trailing failure must not duplicate in transcript");
        assert_eq!(count_said(&ui, "gitfile does not point"), 0, "{look:?}: raw git stderr should start collapsed");
        assert!(ui.find("resume").is_some(), "{look:?}: Resume action should be inside the card");
        assert!(ui.find("send-again-1").is_none(), "{look:?}: Send Again should be hidden while failed");

        // Expanding Details reveals the raw git error once.
        let (x, y) = ui.find("failed-details-toggle").unwrap_or_else(|| panic!("{look:?}: missing Details toggle"));
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        assert_eq!(count_said(&ui, "gitfile does not point"), 1, "{look:?}: raw error should show once when expanded");

        // Once the session recovers (Idle), the 6 prior failures collapse into a single transcript card.
        ui.update(|s, _| {
            let sess = s.sessions.iter_mut().find(|x| x.session_id == "ses_5").unwrap();
            sess.state = SessionState::Idle;
            sess.state_reason = None;
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        assert_eq!(count_said(&ui, "Session failed"), 1, "{look:?}: 6 consecutive failures should collapse to 1 row");
        assert!(said(&ui, "×6"), "{look:?}: collapsed historical row should show ×6");
    }
}

fn login_changed(l: AgentLogin) -> bridge::FromHost {
    bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: agenthost_proto::methods::N_AGENT_LOGIN_CHANGED.into(), params: serde_json::to_value(l).unwrap() })
}

#[test]
fn a_sign_in_follows_the_host_to_its_end() {
    let mut app = demo("settings-agents");
    // Someone else's sign-in (a phone's) is not shown here.
    app.apply(login_changed(agent_login(AgentLoginState::Waiting, None)));
    assert!(app.agent_login.is_none());

    // Ours: the host answered with the page.
    let started = |app: &mut model::App| app.apply(bridge::FromHost::Reply { tag: bridge::Tag::AgentLogin, result: Ok(serde_json::to_value(agent_login(AgentLoginState::Waiting, None)).unwrap()) });
    started(&mut app);
    assert_eq!(app.agent_login.as_ref().map(|l| l.state), Some(AgentLoginState::Waiting));
    app.login_code.replace_text("abc#def");
    app.apply(login_changed(agent_login(AgentLoginState::Checking, None)));
    assert_eq!(app.agent_login.as_ref().map(|l| l.state), Some(AgentLoginState::Checking));

    // Refused: said in the agent's words, and the panel goes (a new try needs a new page).
    app.apply(login_changed(agent_login(AgentLoginState::Failed, Some("That code wasn't accepted."))));
    assert!(app.agent_login.is_none());
    assert_eq!(app.error.as_deref(), Some("Signing in to Claude Code · Work failed: That code wasn't accepted."));
    assert_eq!(app.login_code.text, "", "the old page's code is of no use");

    // Accepted.
    app.error = None;
    started(&mut app);
    app.apply(login_changed(agent_login(AgentLoginState::Done, None)));
    assert!(app.agent_login.is_none());
    assert!(app.notice.as_deref().is_some_and(|n| n.starts_with("Signed in to Claude Code · Work.")), "{:?}", app.notice);
    assert!(app.error.is_none());
}

#[test]
fn settings_offer_to_sign_a_login_in_and_show_the_one_that_waits() {
    use crate::look::Look;
    // `crate::app_offline()` connects to whatever host AGENTHOST_SOCKET names unless told not
    // to; another test's host would replace the scene's logins with its own.
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "settings-agents").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        // Claude Code can be signed in from the app, logged in or not; the demo's other agents can't.
        assert!(ui.find("sign-in-prof_work").is_some(), "{look:?}: no Sign In for the selected login");
        assert!(ui.find("sign-in-codex").is_none() && ui.find("sign-in-antigravity").is_none(), "{look:?}");
        assert!(ui.find("sign-in-panel").is_none(), "{look:?}");

        ui.update(|s, _| s.apply(bridge::FromHost::Reply { tag: bridge::Tag::AgentLogin, result: Ok(serde_json::to_value(agent_login(AgentLoginState::Waiting, None)).unwrap()) }));
        ui.frame(0.016);
        ui.frame(0.016);
        for k in ["sign-in-panel", "login-code", "login-code-submit", "sign-in-cancel"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }

        // Cancel is a real press: the panel goes.
        let (x, y) = ui.find("sign-in-cancel").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("sign-in-panel").is_none(), "{look:?}: Cancel left the panel");
    }
}

// ---- small session improvements ----------------------------------------------------------

fn session_changed(s: &Session) -> bridge::FromHost {
    bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: agenthost_proto::methods::N_SESSION_CHANGED.into(), params: serde_json::to_value(s).unwrap() })
}

/// Archiving is instant, as on the phone: a live session leaves the list before the host
/// answers, what the host says while ending it doesn't bring it back, and a failure does.
#[test]
fn archiving_is_instant_and_undone_if_the_host_refuses() {
    let mut app = demo("session");
    let live = app.sessions.iter().find(|x| !x.state.is_terminal()).unwrap().clone();
    let id = live.session_id.clone();
    app.archive(&id);
    assert!(!app.sessions.iter().any(|x| x.session_id == id), "off the list at once");
    assert!(app.archived.iter().any(|x| x.session_id == id && x.archived_at.is_some()));
    // The host ends it before archiving it: that change keeps it archived here.
    let mut ended = live.clone();
    ended.state = SessionState::Ended;
    app.apply(session_changed(&ended));
    assert!(!app.sessions.iter().any(|x| x.session_id == id), "ending it doesn't bring it back");
    assert!(app.archived.iter().any(|x| x.session_id == id && x.archived_at.is_some() && x.state == SessionState::Ended));
    // A failure puts it back in the list and says so.
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::Archive(id.clone()), result: Err(agenthost_proto::jsonrpc::RpcError { code: -32000, message: "busy".into(), data: None }) });
    assert!(app.sessions.iter().any(|x| x.session_id == id && x.archived_at.is_none()), "back in the list");
    assert!(!app.archived.iter().any(|x| x.session_id == id));
    assert!(app.archiving.is_empty());
    assert_eq!(app.error.as_deref(), Some("Archive session failed: busy"));
    // Success keeps the host's copy.
    app.archive(&id);
    let mut done = ended.clone();
    done.archived_at = Some(42);
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::Archive(id.clone()), result: Ok(serde_json::to_value(&done).unwrap()) });
    assert!(app.archiving.is_empty() && !app.sessions.iter().any(|x| x.session_id == id));
    assert_eq!(app.archived.iter().find(|x| x.session_id == id).and_then(|x| x.archived_at), Some(42));
}

#[test]
fn a_reply_scrolls_the_composer_to_the_caret() {
    for look in [crate::look::Look::Mac, crate::look::Look::Gnome] {
        let mut ui = ui_scene("session", look, (1280.0, 800.0));
        let long: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        ui.update(move |s, tx| {
            s.prompt.replace_text(long.clone());
            s.prompt.set_selection(0, 0);
            tx.focus("prompt", false);
        });
        for _ in 0..30 {
            ui.frame(0.016);
        }
        ui.update(|_, tx| tx.scroll_to_instant("prompt", 0.0, 0.0));
        ui.frame(0.016);
        assert_eq!(ui.scroll_at_bottom("composer-box/scroll"), Some(false), "{look:?}: the box starts scrolled to its top");
        ui.update(|s, tx| {
            s.chat_selection = Some("The flaky part was the sleep.".into());
            s.reply_to_selection(tx);
        });
        for _ in 0..30 {
            ui.frame(0.016);
        }
        assert!(ui_state(&mut ui, |s| s.prompt.text.ends_with("> The flaky part was the sleep.\n\n")));
        assert_eq!(ui.scroll_at_bottom("composer-box/scroll"), Some(true), "{look:?}: the caret under the quote is in view");
    }
}

/// A long transcript has lines in its margin that go to its first message, its latest and
/// places between; ⌘↑ / Ctrl+Home does the same, and ⌘↓ / Ctrl+End goes back down.
#[test]
fn the_top_button_scrolls_a_long_transcript_to_its_start() {
    for look in [crate::look::Look::Mac, crate::look::Look::Gnome] {
        // A short window, so the demo transcript is many screens long.
        let mut ui = ui_scene("session", look, (1280.0, 420.0));
        // One message: nowhere to go, so no lines.
        assert!(ui.find("transcript-nav").is_none(), "{look:?}: a short session has no lines");
        ui.update(|s, _| crate::demo::long_transcript(s, 20));
        for _ in 0..30 {
            ui.frame(0.016);
        }
        assert_eq!(ui.scroll_at_bottom("transcript"), Some(true), "{look:?}: opens at the latest");
        assert!(ui_state(&mut ui, |s| s.far_from_top), "{look:?}: far from the start");
        // A long session: the two ends and three places between, in the margin beside the text.
        for k in ["to-top", "nav-1", "nav-2", "nav-3", "to-bottom"] {
            assert!(ui.find(k).is_some(), "{look:?}: the {k} line shows");
        }
        let column = ui.elements().into_iter().find(|e| e.key.as_deref() == Some("transcript-rows")).unwrap().rect;
        let nav = ui.elements().into_iter().find(|e| e.key.as_deref() == Some("transcript-nav")).unwrap().rect;
        assert!(nav[0] + nav[2] <= column[0] + 0.5, "{look:?}: the lines sit beside the messages, not over them: {nav:?} {column:?}");
        // A line between goes to that message.
        let (x, y) = ui.find("nav-2").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        for _ in 0..120 {
            ui.frame(0.016);
        }
        assert_eq!(ui.scroll_at_bottom("transcript"), Some(false), "{look:?}: the middle line left the end");
        let (x, y) = ui.find("to-bottom").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        for _ in 0..120 {
            ui.frame(0.016);
        }
        assert_eq!(ui.scroll_at_bottom("transcript"), Some(true), "{look:?}: the last line goes to the latest");
        let (x, y) = ui.find("to-top").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        for _ in 0..120 {
            ui.frame(0.016);
        }
        assert!(ui_state(&mut ui, |s| !s.far_from_top), "{look:?}: back at the start");
        assert_eq!(ui.scroll_at_bottom("transcript"), Some(false));
        // The keys: to the bottom, then the top again.
        ui.update(|s, tx| commands::run(s, Cmd::ScrollBottom, tx));
        for _ in 0..120 {
            ui.frame(0.016);
        }
        assert_eq!(ui.scroll_at_bottom("transcript"), Some(true), "{look:?}: back at the latest");
        assert!(ui_state(&mut ui, |s| s.far_from_top));
        ui.update(|s, tx| commands::run(s, Cmd::ScrollTop, tx));
        for _ in 0..120 {
            ui.frame(0.016);
        }
        assert!(ui_state(&mut ui, |s| !s.far_from_top), "{look:?}: the key went to the top");
    }
}

/// Ctrl+Home / ⌘↑ in a message being written moves its caret, as in any text field; in an
/// empty composer they scroll the transcript.
#[test]
fn the_scroll_keys_leave_a_message_being_written_alone() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut app = demo("session");
        app.look = look;
        let none = rune::Mods::default();
        let ev = if look.mac() { rune::KeyEvent { key: rune::Key::Up, mods: rune::Mods { logo: true, ..none } } } else { rune::KeyEvent { key: rune::Key::Home, mods: rune::Mods { cmd: true, ctrl: true, ..none } } };
        let mut tx = rune::Tx::default();
        app.prompt.focused = true;
        app.prompt.replace_text("half a thought");
        assert!(!commands::on_key(&mut app, &ev, &mut tx), "{look:?}: the field keeps the key");
        app.prompt.replace_text("");
        app.far_from_top = true;
        assert!(commands::on_key(&mut app, &ev, &mut tx), "{look:?}: an empty composer scrolls");
        assert!(!app.far_from_top);
    }
}

/// Settings › Agents on a host with model gateways: the key can be replaced
/// and removed; a host without them shows no such section.
#[test]
fn model_gateways_in_settings() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 2400.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "settings-agents-gateways").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        for k in ["model-gateways", "gateway-vercel", "gateway-edit-vercel", "gateway-remove-vercel"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        let texts: Vec<String> = ui.elements().into_iter().filter_map(|e| e.text.or(e.label)).collect();
        assert!(texts.iter().any(|t| t.contains("…9f2c") && t.contains("OpenCode")), "{look:?}: {texts:?}");

        // Replace Key opens a field for it.
        let (x, y) = ui.find("gateway-edit-vercel").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("gateway-key-vercel").is_some(), "{look:?}: no key field");
        assert!(ui.find("gateway-save-vercel").is_some(), "{look:?}");
        ui.update(|s, _| s.gateway_key.replace_text("vck_typed_key"));
        // The row's new controls settle where they belong before they are pressed.
        for _ in 0..40 {
            ui.frame(0.016);
        }
        let (x, y) = ui.find("gateway-save-vercel").unwrap();
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("gateway-key-vercel").is_none(), "{look:?}: Save left the field open");
        ui.update(move |s, _| {
            assert_eq!(s.gateway_key.text, "", "{look:?}: the key is not kept in the app");
            assert!(s.gateway_key.is_secure(), "{look:?}: the next key is typed as dots too");
            assert!(s.gateway_editing.is_none(), "{look:?}");
        });
    }

    // An older host: nothing about gateways.
    let mut app = demo("settings-agents");
    app.model_gateways.clear();
    assert!(!app.host_has_model_gateways());
    let mut ui = crate::app_offline().headless_runtime((1280.0, 2400.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "settings-agents").unwrap().1;
    ui.update(move |s, _| f(s));
    ui.frame(0.016);
    ui.frame(0.016);
    assert!(ui.find("model-gateways").is_none());
}

#[test]
fn an_empty_key_is_not_sent() {
    let mut app = demo("settings-agents-gateways");
    app.edit_gateway_key(Some(ModelGatewayKind::Vercel));
    app.gateway_key.replace_text("   ");
    app.save_gateway_key();
    assert_eq!(app.gateway_editing, Some(ModelGatewayKind::Vercel), "still asking for it");
    assert!(app.error.as_deref().is_some_and(|e| e.contains("Vercel AI Gateway")), "{:?}", app.error);
}

/// A message of yours is drawn as Markdown (a list, bold, code), with the line break you typed
/// kept and a `<tag>` outside code still there; its bubble is no wider than its words. A reply's
/// tables and sections each have a Copy button, in the table's corner and level with the
/// heading, that puts their Markdown on the clipboard and says so.
#[test]
fn messages_draw_as_markdown_and_tables_and_sections_copy_as_markdown() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1400.0), rune::Env::default());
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
        let at = format!("{look:?}");
        let under = |key: &str| {
            let row = els.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{at}: no {key}"));
            let prefix = format!("{}/", row.path);
            (row.clone(), els.iter().filter(|e| e.path.starts_with(&prefix)).cloned().collect::<Vec<_>>())
        };

        // Your message.
        let (row, mine) = under("ev-2");
        let texts: Vec<String> = mine.iter().filter_map(|e| e.text.clone()).map(|t| t.replace(['\u{2066}', '\u{2069}', '\u{202f}'], "")).collect();
        assert_eq!(texts.iter().filter(|t| *t == "•").count(), 2, "{at}: the list isn't a list: {texts:?}");
        assert!(texts.iter().any(|t| t == "How do I check the fix, and how much faster is it?\nI need:"), "{at}: bold or the line break went wrong: {texts:?}");
        assert!(texts.iter().any(|t| t == "the commands for cargo"), "{at}: {texts:?}");
        assert!(texts.iter().any(|t| t == "timings as a table, not in a <details> block"), "{at}: the tag is gone: {texts:?}");
        let words = mine.iter().find(|e| e.key.as_deref() == Some("words")).unwrap();
        assert!(words.rect[2] < 500.0 && words.rect[0] + words.rect[2] <= row.rect[0] + row.rect[2] + 0.5, "{at}: the bubble {:?} doesn't hug its words at the right of {:?}", words.rect, row.rect);

        // The reply: a button per table and per section, where its block is.
        let (reply, theirs) = under("ev-3");
        let find = |key: &str| theirs.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{at}: no {key}")).clone();
        let right = reply.rect[0] + reply.rect[2];
        for (button, block, label) in [("copy-section-0", "section-0", "Copy section as Markdown"), ("copy-table-1", "table-1", "Copy table as Markdown"), ("copy-section-2", "section-2", "Copy section as Markdown")] {
            let (b, x) = (find(button), find(block));
            assert_eq!((b.role, b.label.as_deref()), ("button", Some(label)), "{at}");
            assert!(b.rect[1] >= x.rect[1] - 3.0 && b.rect[1] + b.rect[3] <= x.rect[1] + x.rect[3].max(24.0) + 3.0, "{at}: {button} {:?} isn't at the top of {block} {:?}", b.rect, x.rect);
            assert!(b.rect[0] + b.rect[2] <= right + 0.5 && b.rect[0] + b.rect[2] >= right - 7.0, "{at}: {button} {:?} isn't at the right edge {right}", b.rect);
        }
        // The code block keeps the one it had.
        assert_eq!(theirs.iter().filter(|e| e.label.as_deref() == Some("Copy code")).count(), 1, "{at}");

        let press = |ui: &mut rune::Runtime<model::App>, key: &str| {
            let b = find(key);
            let (x, y) = (b.rect[0] + b.rect[2] / 2.0, b.rect[1] + b.rect[3] / 2.0);
            ui.pointer_move(x, y);
            ui.frame(0.016);
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.016);
            let said = std::rc::Rc::new(std::cell::RefCell::new(None));
            let s2 = said.clone();
            ui.update_if(move |s, _| {
                *s2.borrow_mut() = s.notice.take().or_else(|| s.toasts.last().map(|t| t.text.clone()));
                false
            });
            let said = said.borrow().clone();
            (clipboard.text().map(|t| t.to_string()).unwrap_or_default(), said)
        };
        let (table, said) = press(&mut ui, "copy-table-1");
        assert!(table.starts_with("| Test | File | Before |") && table.lines().count() == 5 && table.ends_with("restarts_host_binary_between_turns_twice |"), "{at}: {table:?}");
        assert_eq!(table.lines().nth(1), Some("| --- | --- | ---: | ---: | --- | --- | --- |"), "{at}");
        assert_eq!(said.as_deref(), Some("Copied table as Markdown"), "{at}");
        let (section, said) = press(&mut ui, "copy-section-0");
        assert!(section.starts_with("## Timings\n\nHere is where each test spends its time:\n\n| Test |") && section.ends_with(&table) && !section.contains("## Next"), "{at}: {section:?}");
        assert_eq!(said.as_deref(), Some("Copied section as Markdown"), "{at}");
        let (section, _) = press(&mut ui, "copy-section-2");
        assert_eq!(section, "## Next\n\nNothing else is slow.", "{at}");
    }
}

/// An archived session being read has Resume next to Unarchive, and so does its row in
/// Settings; an ended or failed one has it where the message box was. It asks the host to
/// start the session again (`session.resume`) and opens it; the host's `session.changed`
/// then puts it back in the list, live. Not on a host too old to do it, and not for a
/// session whose agent never started.
#[test]
fn an_archived_or_ended_session_can_be_resumed() {
    use agenthost_proto::methods::{N_SESSION_CHANGED, SESSION_RESUME};
    let has = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().iter().any(|e| e.key.as_deref() == Some(key));
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let b = ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}"));
        let (x, y) = (b.rect[0] + b.rect[2] / 2.0, b.rect[1] + b.rect[3] / 2.0);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
    };
    let scene = |name: &'static str, protocol: u32| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        let (fake, _from_host, to_host) = bridge::Bridge::fake();
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == name).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.info.as_mut().unwrap().protocol_version = protocol;
            s.bridge = Some(fake);
            s.conn = model::Conn::Connected;
        });
        for _ in 0..3 {
            ui.frame(0.016);
        }
        (ui, to_host)
    };
    let resumes = |to_host: &mut tokio::sync::mpsc::UnboundedReceiver<bridge::ToHost>| {
        let mut ids = vec![];
        while let Ok(cmd) = to_host.try_recv() {
            if let bridge::ToHost::Call { method, params, .. } = cmd {
                if method == SESSION_RESUME {
                    ids.push(params["session_id"].as_str().unwrap().to_string());
                }
            }
        }
        ids
    };

    // An older host: read only, as before.
    let (ui, _to_host) = scene("archived-open", 19);
    assert!(has(&ui, "unarchive") && !has(&ui, "resume"));

    // The archived session's banner.
    let (mut ui, mut to_host) = scene("archived-open", 20);
    assert!(has(&ui, "unarchive") && !has(&ui, "prompt"));
    click(&mut ui, "resume");
    assert_eq!(resumes(&mut to_host), ["ses_a1"]);
    // The host says it is starting, out of the archive: it is a session in the list again,
    // and once idle it has its message box.
    ui.update(|s, _| {
        let mut x = s.session("ses_a1").unwrap().clone();
        x.archived_at = None;
        for (state, reason) in [(SessionState::Starting, Some("resuming")), (SessionState::Idle, None)] {
            x.state = state;
            x.state_reason = reason.map(String::from);
            s.apply(bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: N_SESSION_CHANGED.into(), params: serde_json::to_value(&x).unwrap() }));
        }
        assert!(s.archived.iter().all(|a| a.session_id != "ses_a1") && s.sessions.iter().any(|a| a.session_id == "ses_a1"));
        assert_eq!(s.screen, model::Screen::Session("ses_a1".into()));
    });
    for _ in 0..3 {
        ui.frame(0.016);
    }
    assert!(has(&ui, "prompt") && !has(&ui, "archived-banner") && !has(&ui, "resume"));

    // Its row in Settings: Resume closes Settings and opens the session.
    let (mut ui, mut to_host) = scene("settings-archived", 20);
    click(&mut ui, "resume-ses_a2");
    assert_eq!(resumes(&mut to_host), ["ses_a2"]);
    ui.update(|s, _| {
        assert_eq!(s.screen, model::Screen::Session("ses_a2".into()));
        assert!(s.settings.is_none());
    });

    // A failed session (and an ended one) where the message box was.
    let (mut ui, mut to_host) = scene("failed", 20);
    assert!(!has(&ui, "prompt"));
    click(&mut ui, "resume");
    assert_eq!(resumes(&mut to_host), ["ses_5"]);
    // One whose agent never started has no conversation to pick up.
    let (mut ui, _to_host) = scene("failed", 20);
    ui.update(|s, _| s.sessions.iter_mut().find(|x| x.session_id == "ses_5").unwrap().acp_session_id = None);
    ui.frame(0.016);
    assert!(!has(&ui, "resume"));
}

/// Forking a session checks worktree/checkpoint state via `session.fork_preview`,
/// prompts when dirty or when an earlier-message checkpoint exists, and opens the
/// forked session with its `Forked from …` divider.
#[test]
fn session_forking_prompts_for_dirty_and_checkpoint_and_opens_fork() {
    use agenthost_proto::methods::{SESSION_FORK, SESSION_FORK_PREVIEW};
    let has = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().iter().any(|e| e.key.as_deref() == Some(key));
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let b = ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}"));
        let (x, y) = (b.rect[0] + b.rect[2] / 2.0, b.rect[1] + b.rect[3] / 2.0);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
    };

    let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
    let (fake, _from_host, mut to_host) = bridge::Bridge::fake();
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
    ui.update(move |s, _| {
        f(s);
        s.info.as_mut().unwrap().protocol_version = 28;
        s.bridge = Some(fake);
        s.conn = model::Conn::Connected;
        let sid = match &s.screen {
            model::Screen::Session(id) => id.clone(),
            _ => panic!("expected session screen"),
        };
        if let Some(x) = s.sessions.iter_mut().find(|x| x.session_id == sid) {
            x.side_questions = true;
            x.state = SessionState::Idle;
        }
        // Seed two turns with a forkable cursor between them.
        s.transcripts.insert(
            sid.clone(),
            model::Transcript {
                events: vec![
                    Event { session_id: sid.clone(), seq: 1, kind: EventType::Prompt, payload: serde_json::json!({"text": "first"}), ts: 1000 },
                    Event { session_id: sid.clone(), seq: 2, kind: EventType::AgentMessage, payload: serde_json::json!({"text": "done first"}), ts: 2000 },
                    Event { session_id: sid.clone(), seq: 3, kind: EventType::SessionCursor, payload: serde_json::json!({"cursor_id": "cur_1", "cutoff_seq": 2, "can_fork": true, "has_checkpoint": true}), ts: 3000 },
                    Event { session_id: sid.clone(), seq: 4, kind: EventType::Prompt, payload: serde_json::json!({"text": "second"}), ts: 4000 },
                    Event { session_id: sid.clone(), seq: 5, kind: EventType::AgentMessage, payload: serde_json::json!({"text": "done second"}), ts: 5000 },
                ],
                ..Default::default()
            },
        );
    });
    for _ in 0..3 {
        ui.frame(0.016);
    }

    // Inline "Fork from here" button appears for the forkable cursor.
    assert!(has(&ui, "fork-cursor-cur_1"));
    click(&mut ui, "fork-cursor-cur_1");

    let mut preview_call = None;
    while let Ok(cmd) = to_host.try_recv() {
        if let bridge::ToHost::Call { method, params, .. } = cmd {
            if method == SESSION_FORK_PREVIEW {
                preview_call = Some(params);
            }
        }
    }
    let preview_params = preview_call.expect("expected session.fork_preview call");
    assert_eq!(preview_params["cursor_id"], "cur_1");
    let parent_id = preview_params["session_id"].as_str().unwrap().to_string();

    // Host reports a git checkpoint + uncommitted changes: confirmation dialog opens.
    ui.update(|s, _| {
        s.apply(bridge::FromHost::Reply {
            tag: bridge::Tag::ForkPreview {
                session: parent_id.clone(),
                cursor_id: Some("cur_1".into()),
            },
            result: Ok(serde_json::to_value(SessionForkPreview {
                has_worktree: true,
                branch: Some("agenthost/parent".into()),
                uncommitted_files: 1,
                untracked_files: 1,
                has_checkpoint: true,
            })
            .unwrap()),
        });
    });
    for _ in 0..2 {
        ui.frame(0.016);
    }
    assert!(has(&ui, "fork-confirm-alert"));
    assert!(has(&ui, "fork-checkpoint"));
    assert!(has(&ui, "fork-include-uncommitted"));
    assert!(has(&ui, "fork-last-commit"));

    // Choosing "Restore Files from This Point" sends `session.fork` with `files: "checkpoint"`.
    click(&mut ui, "fork-checkpoint");
    let mut fork_call = None;
    while let Ok(cmd) = to_host.try_recv() {
        if let bridge::ToHost::Call { method, params, .. } = cmd {
            if method == SESSION_FORK {
                fork_call = Some(params);
            }
        }
    }
    let fork_params = fork_call.expect("expected session.fork call");
    assert_eq!(fork_params["cursor_id"], "cur_1");
    assert_eq!(fork_params["files"], "checkpoint");

    // Host returns the forked session: app opens it and shows the "Forked from …" divider.
    ui.update(|s, _| {
        let mut child = s.session(&parent_id).unwrap().clone();
        child.session_id = "ses_fork_1".into();
        child.title = Some("Fork of Original".into());
        child.forked_from = Some(SessionForkOrigin {
            session_id: parent_id.clone(),
            title: Some("Original".into()),
            branch: Some("agenthost/parent".into()),
        });
        s.transcripts.insert(
            "ses_fork_1".into(),
            model::Transcript {
                events: vec![
                    Event { session_id: "ses_fork_1".into(), seq: 1, kind: EventType::Prompt, payload: serde_json::json!({"text": "first"}), ts: 1000 },
                    Event { session_id: "ses_fork_1".into(), seq: 2, kind: EventType::SessionState, payload: serde_json::json!({"state": "created", "forked_from": {"session_id": parent_id, "title": "Original"}}), ts: 3000 },
                ],
                ..Default::default()
            },
        );
        s.apply(bridge::FromHost::Reply {
            tag: bridge::Tag::SessionForked,
            result: Ok(serde_json::to_value(&child).unwrap()),
        });
        assert_eq!(s.screen, model::Screen::Session("ses_fork_1".into()));
    });
    for _ in 0..3 {
        ui.frame(0.016);
    }
    assert!(has(&ui, "forked-from-divider"));
}

/// Editing a sent prompt loads it into the bottom composer (saving any draft for Cancel),
/// calls `session.edit_preview`, asks before reverting files when files changed, sends
/// `session.edit_prompt`, and hides superseded events when `session.rewound` arrives.
#[test]
fn editing_sent_prompt_rewinds_and_asks_on_file_changes() {
    use agenthost_proto::methods::{SESSION_EDIT_PREVIEW, SESSION_EDIT_PROMPT};
    use agenthost_proto::*;

    let has = |ui: &rune::Runtime<model::App>, key: &str| ui.elements().iter().any(|e| e.key.as_deref() == Some(key));
    let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
        let b = ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}"));
        let (x, y) = (b.rect[0] + b.rect[2] / 2.0, b.rect[1] + b.rect[3] / 2.0);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.016);
    };

    let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
    let (fake, _from_host, mut to_host) = bridge::Bridge::fake();
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
    let sid_cell = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let sid_out = sid_cell.clone();
    ui.update(move |s, _| {
        f(s);
        s.info.as_mut().unwrap().protocol_version = PROTOCOL_VERSION;
        s.bridge = Some(fake);
        s.conn = model::Conn::Connected;
        // Paired non-admin desktop can edit prompts too (`Sessions` capability).
        s.admin = false;
        let sid = match &s.screen {
            model::Screen::Session(id) => id.clone(),
            _ => panic!("expected session screen"),
        };
        *sid_out.borrow_mut() = sid.clone();
        if let Some(sess) = s.sessions.iter_mut().find(|x| x.session_id == sid) {
            sess.state = SessionState::Idle;
            sess.side_questions = true;
            sess.acp_session_id = Some("acp_1".into());
        }
        s.prompt.replace_text("unsent draft");
        s.transcripts.insert(
            sid.clone(),
            model::Transcript {
                events: vec![
                    Event { session_id: sid.clone(), seq: 1, kind: EventType::Prompt, payload: serde_json::json!({"text": "turn one", "tracked": true}), ts: 1000 },
                    Event { session_id: sid.clone(), seq: 2, kind: EventType::SessionState, payload: serde_json::json!({"state": "running", "prompt_seq": 1}), ts: 1050 },
                    Event { session_id: sid.clone(), seq: 3, kind: EventType::AgentMessage, payload: serde_json::json!({"text": "reply one"}), ts: 1100 },
                    Event { session_id: sid.clone(), seq: 4, kind: EventType::SessionCursor, payload: serde_json::json!({"cursor_id": "cur_1", "cutoff_seq": 3, "can_fork": true, "has_checkpoint": true}), ts: 1150 },
                    Event { session_id: sid.clone(), seq: 5, kind: EventType::Prompt, payload: serde_json::json!({"text": "turn two typo", "tracked": true}), ts: 1200 },
                    Event { session_id: sid.clone(), seq: 6, kind: EventType::SessionState, payload: serde_json::json!({"state": "running", "prompt_seq": 5}), ts: 1250 },
                    Event { session_id: sid.clone(), seq: 7, kind: EventType::AgentMessage, payload: serde_json::json!({"text": "wrong reply"}), ts: 1300 },
                ],
                last_seq: 7,
                ..Default::default()
            },
        );
    });
    let sid = sid_cell.borrow().clone();
    for _ in 0..3 {
        ui.frame(0.016);
    }

    assert!(has(&ui, "edit-sent-1"));
    assert!(has(&ui, "edit-sent-5"));

    // Click Edit on Turn 2: composer loads its text and shows the edit banner.
    click(&mut ui, "edit-sent-5");
    for _ in 0..30 {
        ui.frame(0.016);
    }
    assert!(has(&ui, "edit-prompt-bar"));
    ui.update(|s, _| assert_eq!(s.prompt.text, "turn two typo"));

    // Cancel restores the previous unsent draft.
    click(&mut ui, "cancel-edit-prompt");
    for _ in 0..30 {
        ui.frame(0.016);
    }
    assert!(!has(&ui, "edit-prompt-bar"));
    ui.update(|s, _| assert_eq!(s.prompt.text, "unsent draft"));

    // Re-enter edit mode on Turn 2, edit the text, and submit.
    click(&mut ui, "edit-sent-5");
    ui.update(|s, _| {
        s.prompt.replace_text("turn two corrected");
        s.send_prompt();
    });
    let mut preview_call = None;
    let mut preview_tag = None;
    while let Ok(cmd) = to_host.try_recv() {
        if let bridge::ToHost::Call { tag, method, params } = cmd {
            if method == SESSION_EDIT_PREVIEW {
                preview_call = Some(params);
                preview_tag = Some(tag);
            }
        }
    }
    let preview_params = preview_call.expect("expected session.edit_preview call");
    assert_eq!(preview_params["prompt_seq"], 5);

    // Host reports 2 changed files: confirmation dialog opens.
    ui.update(|s, _| {
        s.apply(bridge::FromHost::Reply {
            tag: preview_tag.unwrap(),
            result: Ok(serde_json::to_value(SessionEditPreview {
                can_edit: true,
                reason: None,
                has_checkpoint: true,
                files_changed: true,
                changed_files: 2,
            })
            .unwrap()),
        });
    });
    for _ in 0..2 {
        ui.frame(0.016);
    }
    assert!(has(&ui, "edit-confirm-alert"));
    assert!(has(&ui, "edit-revert-files"));
    assert!(has(&ui, "edit-keep-files"));

    // Choose "Revert Files & Resend": sends `session.edit_prompt` with `restore_files: true`.
    click(&mut ui, "edit-revert-files");
    let mut edit_call = None;
    while let Ok(cmd) = to_host.try_recv() {
        if let bridge::ToHost::Call { method, params, .. } = cmd {
            if method == SESSION_EDIT_PROMPT {
                edit_call = Some(params);
            }
        }
    }
    let edit_params = edit_call.expect("expected session.edit_prompt call");
    assert_eq!(edit_params["prompt_seq"], 5);
    assert_eq!(edit_params["text"], "turn two corrected");
    assert_eq!(edit_params["restore_files"], true);

    // Host emits `session.rewound` + new prompt: superseded prompt #5 disappears cleanly.
    ui.update(|s, _| {
        let tr = s.transcripts.get_mut(&sid).unwrap();
        tr.events.push(Event {
            session_id: sid.clone(),
            seq: 8,
            kind: EventType::SessionRewound,
            payload: serde_json::json!({"cutoff_seq": 3, "replaced_prompt_seq": 5, "restored_files": true}),
            ts: 1400,
        });
        tr.events.push(Event {
            session_id: sid.clone(),
            seq: 9,
            kind: EventType::Prompt,
            payload: serde_json::json!({"text": "turn two corrected", "tracked": true}),
            ts: 1450,
        });
        tr.events.push(Event {
            session_id: sid.clone(),
            seq: 10,
            kind: EventType::SessionState,
            payload: serde_json::json!({"state": "running", "prompt_seq": 9}),
            ts: 1500,
        });
        tr.last_seq = 10;
    });
    for _ in 0..3 {
        ui.frame(0.016);
    }
    assert!(!has(&ui, "ev-5"));
    assert!(has(&ui, "ev-9"));
    assert!(has(&ui, "edit-sent-9"));
}

/// The message box styles Markdown as it is typed: code between backticks is drawn monospaced
/// (wider, for a row of `i`s) and bold text bold (wider too), while half-written Markdown is
/// drawn as plain text; and the text itself, which is what gets sent, is never changed.
#[test]
fn the_message_box_styles_markdown_as_you_type() {
    for look in [crate::look::Look::Mac, crate::look::Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session-markdown").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        let width = |ui: &mut rune::Runtime<model::App>, text: &'static str| {
            ui.update(move |s, _| s.prompt.replace_text(text));
            for _ in 0..3 {
                ui.frame(0.016);
            }
            let field = ui.elements().into_iter().find(|e| e.key.as_deref() == Some("prompt")).expect("the message box");
            assert_eq!(field.text.as_deref(), Some(text), "{look:?}: the text was changed");
            field.text_size.expect("laid out")[0]
        };
        let (open, code) = (width(&mut ui, "`iiiiiiiiiiiiiiiiiiiiiiii"), width(&mut ui, "`iiiiiiiiiiiiiiiiiiiiiiii`"));
        assert!(code > open * 1.4, "{look:?}: code isn't monospaced ({code} against {open} unstyled)");
        let (open, bold) = (width(&mut ui, "**mmmm wwww mmmm wwww mmmm"), width(&mut ui, "**mmmm wwww mmmm wwww mmmm**"));
        let marks = open - width(&mut ui, "mmmm wwww mmmm wwww mmmm");
        assert!(bold > open + marks + 2.0, "{look:?}: bold isn't bold ({bold} against {open} unstyled plus {marks} of marks)");
        // Several lines, with a fence left open: laid out, and still what was typed.
        width(&mut ui, "# Plan\n> quoted **x**\n- [x] `done`\n```sh\ncargo test");
    }
}

/// How long one commit takes with a long session open while a reply streams in: each pass
/// adds a word to the live reply, as a token from the agent does, and draws a frame. Prints
/// the time; fails only if a commit costs much more than a frame even in a debug build, which
/// it did (some 490 ms) when every row of the session was built for each commit.
///
/// `cargo test long_transcript_commit_time -- --nocapture` shows the numbers.
#[test]
fn long_transcript_commit_time() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        ui.update(move |s, _| {
            crate::demo::long_transcript(s, 300);
            s.look = look;
        });
        for _ in 0..4 {
            ui.frame(0.016);
        }
        let n = 40;
        let t0 = Instant::now();
        for i in 0..n {
            ui.update(move |s, _| s.transcripts.get_mut("ses_1").unwrap().live.push_str(if i % 9 == 8 { "\n\n" } else { "word " }));
            ui.frame(0.016);
        }
        let each = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
        let events = ui.elements().len();
        eprintln!("{look:?}: {each:.2} ms a commit, 300 turns, {events} elements on screen");
        assert!(each < COMMIT_BUDGET_MS, "{look:?}: a commit with a long session open takes {each:.1} ms");
        // Only the rows near the end are built; the first ones are once you go to the top.
        assert!(ui.find("live").is_some(), "{look:?}: the reply arriving is on screen");
        assert!(ui.find("ev-2").is_none(), "{look:?}: the first message isn't built while the end shows");
        ui.update(|s, tx| commands::run(s, Cmd::ScrollTop, tx));
        for _ in 0..90 {
            ui.frame(0.016);
        }
        assert!(ui.find("ev-2").is_some(), "{look:?}: the first message, at the top");
        assert!(ui.find("live").is_none(), "{look:?}: and the end isn't built there");
    }
}

/// What a streaming commit may cost in a debug build before `long_transcript_commit_time` fails.
const COMMIT_BUDGET_MS: f64 = 150.0;

// ---- the command palette and the keyboard -------------------------------------------------

#[test]
fn the_palette_ranks_what_is_typed() {
    use crate::palette::score;
    assert!(score("", "New Session", "").is_some(), "nothing typed: everything");
    assert!(score("zzz", "New Session", "start").is_none());
    assert!(score("new", "New Session", "") > score("new", "Start a New Note", ""), "starting the title beats a word inside it");
    assert!(score("sess", "New Session", "") > score("sess", "Possessive", ""), "a word's start beats the middle of one");
    assert!(score("cancel", "Stop the Turn", "cancel interrupt").is_some(), "found by another word for it");
    assert!(score("stop", "Stop the Turn", "cancel") > score("stop", "Archive Session", "stop end"), "the title beats the other words");
    assert!(score("nws", "New Session", "").is_some(), "letters in order");
    assert!(score("new ses", "New Session", "").is_some() && score("new zzz", "New Session", "").is_none(), "every word must be found");
}

/// ⌘K / Ctrl+K opens the palette over anything, typing narrows it, the arrows pick, Return
/// runs, and each command says its keys. What can't be done now isn't listed.
#[test]
fn the_palette_finds_and_runs_commands_and_sessions() {
    use crate::look::Look;
    use crate::palette::{found, Target};
    let press = |ui: &mut rune::Runtime<model::App>, key: rune::Key, mods: rune::Mods| {
        ui.key(rune::KeyEvent { key, mods });
        ui.frame(0.016);
        ui.frame(0.016);
    };
    let typed = |ui: &mut rune::Runtime<model::App>, text: &str| {
        for c in text.chars() {
            ui.key(rune::KeyEvent { key: rune::Key::Text(c.to_string()), mods: rune::Mods::default() });
            ui.frame(0.016);
        }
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
        let mut ui = crate::app_offline().headless_runtime((1280.0, 900.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "sidebar").unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("palette").is_none());
        let k = if look.mac() { rune::Mods { logo: true, ..Default::default() } } else { rune::Mods { ctrl: true, ..Default::default() } };
        press(&mut ui, rune::Key::Text("k".into()), k);
        assert!(read(&mut ui, &|s| s.palette.open), "{look:?}: the palette's key opens it");
        assert!(ui.find("palette").is_some() && ui.find("palette-input").is_some() && ui.find("palette-row-0").is_some(), "{look:?}");
        // Nothing typed: other sessions first, then the commands that can run now.
        assert!(read(&mut ui, &|s| {
            let list = found(s);
            matches!(list[0].target, Target::Session(_))
                && list.iter().any(|i| i.target == Target::Cmd(Cmd::NewSession) && !i.keys.is_empty())
                && !list.iter().any(|i| i.target == Target::Session("ses_1".into()))
        }), "{look:?}: sessions other than the open one, and commands with their keys");
        // Typed, the best match is first and picked; Return runs it.
        typed(&mut ui, "shortc");
        assert!(read(&mut ui, &|s| s.palette.query.text == "shortc" && found(s).first().is_some_and(|i| i.target == Target::Cmd(Cmd::Shortcuts))), "{look:?}: typing goes to the palette's field");
        press(&mut ui, rune::Key::Enter, rune::Mods::default());
        assert!(read(&mut ui, &|s| !s.palette.open && s.shortcuts_open), "{look:?}: Return runs the picked command and closes the palette");
        assert!(ui.find("palette").is_none() && ui.find("shortcuts-window").is_some(), "{look:?}");
        press(&mut ui, rune::Key::Escape, rune::Mods::default());
        // A session by name; ↓ then ↑ comes back to the first.
        press(&mut ui, rune::Key::Text("k".into()), k);
        typed(&mut ui, "rate-limit");
        press(&mut ui, rune::Key::Down, rune::Mods::default());
        press(&mut ui, rune::Key::Up, rune::Mods::default());
        press(&mut ui, rune::Key::Enter, rune::Mods::default());
        assert!(read(&mut ui, &|s| s.screen == Screen::Session("ses_s1".into())), "{look:?}: a session found by its title opens");
        // Nothing found says so; Escape closes without doing anything.
        press(&mut ui, rune::Key::Text("k".into()), k);
        typed(&mut ui, "qqqqzz");
        let seen = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let seen2 = seen.clone();
        ui.update_if(move |s, _| {
            *seen2.borrow_mut() = format!("open={} query={:?} prompt={:?} found={}", s.palette.open, s.palette.query.text, s.prompt.text, found(s).len());
            false
        });
        assert!(ui.find("palette-none").is_some() && ui.find("palette-row-0").is_none(), "{look:?}: {}", seen.borrow());
        press(&mut ui, rune::Key::Escape, rune::Mods::default());
        assert!(read(&mut ui, &|s| !s.palette.open && s.screen == Screen::Session("ses_s1".into())), "{look:?}");
    }
}

/// Every command the palette lists has a title, and its keys (if any) parse; the shortcuts
/// window shows all of its sections.
#[test]
fn every_palette_command_is_named_and_the_shortcuts_window_shows_every_section() {
    use crate::look::Look;
    for look in [Look::Mac, Look::Gnome] {
        let mut app = demo("session");
        app.look = look;
        for cmd in commands::ALL {
            assert!(!commands::title(&app, cmd).is_empty(), "{cmd:?}");
        }
        let sections = crate::sheet::shortcut_sections(&app);
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1400.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, tx| {
            f(s);
            s.look = look;
            commands::run(s, Cmd::Shortcuts, tx);
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let shown: Vec<String> = ui.elements().into_iter().filter_map(|e| e.text).collect();
        for (title, _) in &sections {
            assert!(shown.iter().any(|t| t == title), "{look:?}: the {title} section isn't in the window");
        }
        assert!(shown.iter().any(|t| t.starts_with("Command palette")), "{look:?}");
    }
}

/// ⌥↑ / Ctrl+↑ picks the latest message; the arrows move, Return opens a row's steps, C
/// copies, R quotes it in the message box, and typing anything else carries on writing.
#[test]
fn messages_can_be_picked_copied_and_replied_to_with_the_keyboard() {
    let mut app = demo("session");
    app.approvals.clear();
    let mut tx = rune::Tx::default();
    let key = |k: rune::Key| rune::KeyEvent { key: k, mods: rune::Mods::default() };
    assert!(app.msg_sel.is_none());
    commands::run(&mut app, Cmd::PrevMessage, &mut tx);
    let last = app.msg_sel.clone().expect("the latest message is picked");
    commands::run(&mut app, Cmd::PrevMessage, &mut tx);
    let before = app.msg_sel.clone().unwrap();
    assert_ne!(before, last, "and then the one before it");
    assert!(crate::session::message_key(&mut app, &key(rune::Key::Down), &mut tx));
    assert_eq!(app.msg_sel.as_ref(), Some(&last));
    // Up to the first row with steps: Return opens them.
    let mut opened = false;
    for _ in 0..20 {
        let had = app.expanded.len();
        assert!(crate::session::message_key(&mut app, &key(rune::Key::Enter), &mut tx));
        if app.expanded.len() != had {
            opened = true;
            break;
        }
        crate::session::message_key(&mut app, &key(rune::Key::Up), &mut tx);
    }
    assert!(opened, "a row of steps opens with Return");
    // The agent's reply: R quotes it and lets go.
    app.msg_sel = Some("row-ev-11".into());
    assert!(crate::session::message_key(&mut app, &key(rune::Key::Text("r".into())), &mut tx));
    assert!(app.msg_sel.is_none() && app.prompt.text.starts_with("> The test passes locally."), "{:?}", app.prompt.text);
    // Any other key lets go and is typed.
    app.msg_sel = Some("row-ev-11".into());
    assert!(!crate::session::message_key(&mut app, &key(rune::Key::Text("x".into())), &mut tx));
    assert!(app.msg_sel.is_none());
    // Escape lets go and keeps the key.
    app.msg_sel = Some("row-ev-11".into());
    assert!(crate::session::message_key(&mut app, &key(rune::Key::Escape), &mut tx));
    assert!(app.msg_sel.is_none());
}

/// The browser panel is open in the session it was opened in: another session, or Notes,
/// doesn't show an empty browser, and going back brings it back.
#[test]
fn the_browser_panel_belongs_to_the_session_it_was_opened_in() {
    let mut app = demo("sidebar");
    app.admin = true;
    app.info.as_mut().unwrap().protocol_version = 12;
    assert_eq!(app.screen, Screen::Session("ses_1".into()));
    assert!(app.browser_allowed());
    assert!(app.toggle_browser());
    assert_eq!(app.panel_shown(), Some(model::PanelTab::Browser));
    app.open_session("ses_s1");
    assert_eq!(app.panel_shown(), None, "another session doesn't get it");
    app.open_notes();
    assert_eq!(app.panel_shown(), None, "nor does Notes");
    // A terminal opened meanwhile doesn't stop it coming back.
    app.open_session("ses_s1");
    app.show_panel(model::PanelTab::Terminal);
    app.open_session("ses_1");
    assert_eq!(app.panel_shown(), Some(model::PanelTab::Browser), "back where it was opened");
    // Hidden there, it stays hidden there.
    assert!(!app.toggle_browser());
    app.open_session("ses_s1");
    app.open_session("ses_1");
    assert_ne!(app.panel_shown(), Some(model::PanelTab::Browser));
}

/// Files dragged from another app (a file manager, an editor's tab) attach wherever on the
/// window they are let go, and the chat says so while they're over it. An ended session
/// takes none.
#[test]
fn files_dropped_on_the_window_attach_to_the_message() {
    let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
    let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "composer-paste").unwrap().1;
    ui.update(move |s, _| {
        f(s);
        s.files.clear();
    });
    ui.frame(0.016);
    ui.frame(0.016);
    let a = std::fs::canonicalize("Cargo.toml").unwrap();
    let b = std::fs::canonicalize("README.md").unwrap();
    let mid = |ui: &rune::Runtime<model::App>, key: &str| {
        let r = ui.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}")).rect;
        (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
    };
    let count = |ui: &mut rune::Runtime<model::App>| {
        let n = std::rc::Rc::new(std::cell::Cell::new(0));
        let n2 = n.clone();
        ui.update_if(move |s, _| {
            n2.set(s.files.values().map(|v| v.len()).sum());
            false
        });
        n.get()
    };
    assert!(ui.find("drop-overlay").is_none());

    // Two files over the transcript: the chat says they'll be attached, and letting go does it.
    let at = mid(&ui, "transcript");
    ui.drag_files(vec![a.clone(), b.clone()], Some(at));
    ui.frame(0.016);
    assert!(ui.find("drop-overlay").is_some(), "the chat shows where the files go");
    assert!(ui.elements().iter().any(|e| e.text.as_deref() == Some("Drop to attach 2 files")));
    ui.drop_files(vec![a.clone(), b.clone()], Some(at));
    ui.frame(0.016);
    assert_eq!(count(&mut ui), 2);
    assert!(ui.find("drop-overlay").is_none(), "gone once dropped");

    // The message box and the sidebar take them too; a drag that leaves shows nothing.
    for key in ["prompt", "sidebar"] {
        ui.update(|s, _| s.files.clear());
        // A drag reaching a tree that changed this frame waits for its build.
        ui.frame(0.016);
        let at = mid(&ui, key);
        ui.drag_files(vec![a.clone()], Some(at));
        ui.frame(0.016);
        assert!(ui.find("drop-overlay").is_some(), "{key}");
        ui.drop_files(vec![a.clone()], Some(at));
        ui.frame(0.016);
        assert_eq!(count(&mut ui), 1, "dropped on {key}");
    }
    ui.drag_files(vec![a.clone()], Some(at));
    ui.frame(0.016);
    ui.drag_files_leave();
    ui.frame(0.016);
    assert!(ui.find("drop-overlay").is_none(), "a drag that leaves the window clears it");

    // An ended session takes no files.
    ui.update(|s, _| {
        s.files.clear();
        for x in s.sessions.iter_mut() {
            x.state = SessionState::Ended;
        }
    });
    ui.frame(0.016);
    ui.frame(0.016);
    let at = mid(&ui, "transcript");
    ui.drag_files(vec![a.clone()], Some(at));
    ui.frame(0.016);
    assert!(ui.find("drop-overlay").is_none());
    ui.drop_files(vec![a], Some(at));
    ui.frame(0.016);
    assert_eq!(count(&mut ui), 0);
}

/// The composer's approval-mode control: a grey shield that opens the mode menu, the one-time
/// warning when the host asks for it, then the orange chip and the sidebar bolt in Run
/// everything. Automations' runs get no control.
#[test]
fn the_approval_mode_chip_menu_warning_and_bolts() {
    use crate::bridge::{FromHost, Tag};
    use crate::look::Look;
    use agenthost_proto::jsonrpc::{codes, RpcError};
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
            let cur = s.current().unwrap().session_id.clone();
            let x = s.sessions.iter_mut().find(|x| x.session_id == cur).unwrap();
            x.state = SessionState::Idle;
            x.automation_id = None;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        let sid = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let s2 = sid.clone();
        ui.update_if(move |s, _| {
            *s2.borrow_mut() = s.current().unwrap().session_id.clone();
            false
        });
        let sid = sid.borrow().clone();
        let click = |ui: &mut rune::Runtime<model::App>, key: &str| {
            let (x, y) = ui.find(key).unwrap_or_else(|| panic!("{look:?}: {key} is not on screen"));
            ui.pointer_down(x, y);
            ui.pointer_up(x, y);
            ui.frame(0.016);
            ui.frame(0.016);
        };
        let reply = |ui: &mut rune::Runtime<model::App>, result: Result<serde_json::Value, RpcError>| {
            let sid = sid.clone();
            ui.update(move |s, _| s.apply(FromHost::Reply { tag: Tag::ApprovalMode(sid), result }));
            ui.frame(0.016);
            ui.frame(0.016);
        };

        assert!(ui.find("approval-chip").is_some(), "{look:?}: the control is in the composer");
        assert!(ui.find(&format!("bolt-{sid}")).is_none(), "{look:?}");
        click(&mut ui, "approval-chip");
        for k in ["approval-menu", "approval-ask", "approval-ask-less", "approval-run-everything"] {
            assert!(ui.find(k).is_some(), "{look:?}: {k}");
        }
        click(&mut ui, "approval-run-everything");
        assert!(ui.find("approval-menu").is_none(), "{look:?}: picking closes the menu");

        // The host wants the warning seen first: it shows, and Cancel leaves the mode alone.
        reply(&mut ui, Err(RpcError::new(codes::CONFIRMATION_REQUIRED, "confirm first")));
        assert!(ui.find("run-everything-alert").is_some(), "{look:?}");
        click(&mut ui, "cancel-run-everything");
        assert!(ui.find("run-everything-alert").is_none(), "{look:?}");

        // Confirmed: the host answers with the session in Run everything.
        reply(&mut ui, Err(RpcError::new(codes::CONFIRMATION_REQUIRED, "confirm first")));
        click(&mut ui, "confirm-run-everything");
        assert!(ui.find("run-everything-alert").is_none(), "{look:?}");
        let s3 = sid.clone();
        let mut updated = None;
        let cell = std::rc::Rc::new(std::cell::RefCell::new(None));
        let c2 = cell.clone();
        ui.update_if(move |s, _| {
            let mut x = s.session(&s3).unwrap().clone();
            x.approval_mode = ApprovalMode::RunEverything;
            *c2.borrow_mut() = Some(x);
            false
        });
        if let Some(x) = cell.borrow().clone() {
            updated = Some(serde_json::to_value(x).unwrap());
        }
        reply(&mut ui, Ok(updated.unwrap()));
        assert!(ui.find(&format!("bolt-{sid}")).is_some(), "{look:?}: the sidebar shows the bolt");
        let r = std::rc::Rc::new(std::cell::Cell::new(None));
        let r2 = r.clone();
        let s4 = sid.clone();
        ui.update_if(move |s, _| {
            r2.set(s.session(&s4).map(|x| x.approval_mode));
            false
        });
        assert_eq!(r.get(), Some(ApprovalMode::RunEverything), "{look:?}");

        // An automation's run: no control.
        let s5 = sid.clone();
        ui.update(move |s, _| s.sessions.iter_mut().find(|x| x.session_id == s5).unwrap().automation_id = Some("aut_x".into()));
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("approval-chip").is_none(), "{look:?}");
    }
}

/// The model popover with many models: no taller than eight rows, a search field focused on
/// opening that narrows the list, the arrows picking and Return setting the model. With the
/// demo's four models there is no field.
#[test]
fn the_model_popover_scrolls_and_searches_many_models() {
    use rune::{Key, KeyEvent, Mods};
    for look in [crate::look::Look::Mac, crate::look::Look::Gnome] {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 800.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == "session").unwrap().1;
        ui.update(move |s, _| {
            s.look = look;
            f(s);
            s.approvals.clear();
            s.toggle_model_menu();
        });
        ui.frame(0.016);
        ui.frame(0.016);
        assert!(ui.find("model-popover").is_some(), "{look:?}: the popover opens");
        assert!(ui.find("model-search").is_none(), "{look:?}: four models need no search");
        ui.update(|s, _| s.toggle_model_menu());
        ui.frame(0.016);
        assert!(ui.find("model-popover").is_none(), "{look:?}: and closes");

        ui.update(|s, _| {
            let sess = s.sessions.iter_mut().find(|x| x.session_id == "ses_1").unwrap();
            let o = sess.config_options.iter_mut().find(|o| o.id == "model").unwrap();
            for (i, name) in ["Luna", "Astra", "Sol", "Terra", "Pickle"].iter().cycle().take(40).enumerate() {
                o.options.push(SessionConfigValue { value: format!("m{i:02}"), name: format!("Provider / {name} {i}"), description: None });
            }
            s.toggle_model_menu();
        });
        ui.frame(0.016);
        ui.frame(0.016);
        fn rect(ui: &rune::Runtime<model::App>, k: &str) -> [f32; 4] {
            ui.presented(k).unwrap_or_else(|| panic!("{k} is not on screen")).0
        }
        fn key(ui: &mut rune::Runtime<model::App>, k: Key) {
            ui.key(KeyEvent { key: k, mods: Mods::default() });
            ui.frame(0.016);
            ui.frame(0.016);
        }
        let row_h = if look == crate::look::Look::Mac { 30.0 } else { 40.0 };
        assert!((rect(&ui, "model-m00")[3] - row_h).abs() < 0.5, "{look:?}: a plain row is {row_h} tall");
        let list = rect(&ui, "model-list");
        assert!((list[3] - row_h * model::MODEL_ROWS as f32).abs() < 1.0, "{look:?}: the list is {} tall, rows {row_h}", list[3]);
        let pop = rect(&ui, "model-popover");
        assert!(pop[1] >= 0.0, "{look:?}: the popover {pop:?} is in the window");
        assert!(ui.find("model-search").is_some(), "{look:?}: the search field");

        for c in "luna".chars() {
            key(&mut ui, Key::Text(c.to_string()));
        }
        let out = std::rc::Rc::new(std::cell::RefCell::new((String::new(), 0usize)));
        let o = out.clone();
        ui.update(move |s, _| *o.borrow_mut() = (s.model_search.text.clone(), s.model_matches().len()));
        assert_eq!(*out.borrow(), ("luna".to_string(), 8), "{look:?}: typing narrows to the Lunas");
        assert!(ui.find("model-opus").is_none(), "{look:?}: Opus is hidden");
        assert!(ui.find("model-m00").is_some() && ui.find("model-m05").is_some(), "{look:?}");

        // Down picks the second Luna, Return sets it and closes.
        key(&mut ui, Key::Down);
        key(&mut ui, Key::Enter);
        let o = out.clone();
        ui.update(move |s, _| {
            let cur = model::App::config_option(s.session("ses_1").unwrap(), "model").unwrap().current_value.clone();
            *o.borrow_mut() = (cur, s.menu.is_some() as usize);
        });
        assert_eq!(*out.borrow(), ("m05".to_string(), 0), "{look:?}: the second Luna is set and the popover closed");

        // Escape clears a search first, then closes.
        ui.update(|s, _| s.toggle_model_menu());
        ui.frame(0.016);
        key(&mut ui, Key::Text("zzz".into()));
        assert!(ui.find("model-none").is_some(), "{look:?}: nothing matches");
        key(&mut ui, Key::Escape);
        assert!(ui.find("model-popover").is_some() && ui.find("model-none").is_none(), "{look:?}: Escape cleared the search");
        key(&mut ui, Key::Escape);
        assert!(ui.find("model-popover").is_none(), "{look:?}: and then closed");
    }
}

/// Home lists what needs you over the host's numbers, in both looks; its rows open their
/// sessions, Approve answers from the list, the range asks again, and the sidebar's Home
/// row brings the screen back.
#[test]
fn home_shows_what_needs_you_and_the_numbers() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            // No host here: without the bridge nothing reports the connection down.
            s.bridge = None;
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
    let shown = [
        "nav-home", "nav-home-count", "home-new", "home-needs", "need-approval-apr_1", "need-deny-apr_1", "need-approve-apr_1", "need-unread-ses_q",
        "home-range", "home-range-today", "home-range-7-days", "home-range-30-days", "home-range-all",
        "home-tile-sessions", "home-tile-prs", "home-tile-worked", "home-tile-waited",
        "home-flow", "home-flow-parallel", "home-flow-autonomy", "home-flow-remote", "home-flow-off-hours",
        "home-chart", "home-bars", "home-bar-0", "home-bar-13", "home-agents", "home-agent-claude", "home-agent-opencode", "home-approvals", "home-asked-0", "home-asked-2",
        "home-bottom", "home-projects", "home-project-ws_1", "home-project-ws_quick", "home-tokens", "home-tokens-agent-claude",
    ];
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = open("home-numbers", look);
        for k in shown {
            assert!(ui.find(k).is_some(), "{look:?}: {k} is not on screen");
        }
        assert!(ui.find("home-old-host").is_none() && ui.find("home-quick").is_none(), "{look:?}");
        // A host on protocol 23..28 keeps the classic 4+3 layout without empty extended rows.
        ui.update(|s, _| s.info.as_mut().unwrap().protocol_version = 28);
        ui.frame(0.016);
        assert!(ui.find("home-tile-sessions").is_some() && ui.find("home-flow").is_none() && ui.find("home-bottom").is_none(), "{look:?}");
        ui.update(|s, _| s.info.as_mut().unwrap().protocol_version = 29);
        ui.frame(0.016);
        // A session is listed once, for its most pressing reason, whether or not its pull
        // request is open.
        assert!(ui.find("need-pr-ses_3").is_some(), "{look:?}");
        ui.update(|s, _| {
            for id in ["ses_q", "ses_1"] {
                let x = s.sessions.iter_mut().find(|x| x.session_id == id).unwrap();
                x.pull_request = Some(agenthost_proto::SessionPullRequest { number: 7, url: "https://example.com/7".into(), state: Some(agenthost_proto::PullRequestState::Open) });
            }
        });
        ui.frame(0.016);
        assert!(ui.find("need-unread-ses_q").is_some() && ui.find("need-approval-apr_1").is_some(), "{look:?}");
        assert!(ui.find("need-pr-ses_q").is_none() && ui.find("need-pr-ses_1").is_none() && ui.find("need-pr-ses_3").is_some(), "{look:?}");
        assert!(state(&mut ui, &|s| s.needs().len() == 3), "{look:?}");
        assert!(state(&mut ui, &|s| s.needs_count() == 2 && s.home_summary().ends_with("2 need you")), "{look:?}");
        // An older host: what needs you still shows; the numbers ask for an update.
        let ui = open("home", look);
        for k in ["nav-home", "home-new", "home-old-host"] {
            assert!(ui.find(k).is_some(), "{look:?} old host: {k} is not on screen");
        }
        assert!(ui.find("home-tile-sessions").is_none() && ui.find("home-chart").is_none(), "{look:?}");
    }
    let mut ui = open("home-numbers", Look::Mac);
    // A period: the old numbers go until the host answers for the new one.
    click(&mut ui, "home-range-30-days");
    assert!(state(&mut ui, &|s| s.stats_range == crate::home::Range::Month && s.stats.is_none()));
    assert!(ui.find("home-tile-sessions").is_some() && ui.find("home-bars").is_none());
    // The unread reply opens its session, and is read; Home's row comes back.
    click(&mut ui, "need-unread-ses_q");
    assert!(state(&mut ui, &|s| s.screen == Screen::Session("ses_q".into())));
    assert!(ui.find("home-needs").is_none());
    click(&mut ui, "nav-home");
    assert!(state(&mut ui, &|s| s.screen == Screen::Home && s.needs_count() == 1));
    assert!(ui.find("need-unread-ses_q").is_none());
    // Approve answers from the list without leaving Home.
    click(&mut ui, "need-approve-apr_1");
    assert!(state(&mut ui, &|s| s.screen == Screen::Home && s.approvals.is_empty() && s.needs_count() == 0));
    assert!(ui.find("need-approval-apr_1").is_none() && ui.find("nav-home-count").is_none());
    // The command, as the palette and the View menu run it.
    let mut ui = open("session", Look::Gnome);
    ui.update(|s, tx| commands::run(s, Cmd::Home, tx));
    ui.frame(0.016);
    assert!(state(&mut ui, &|s| s.screen == Screen::Home));
}

/// New Automation's "Describe it" takes dictation like the message box: the words go into
/// it, not the composer behind the sheet, and Set Up waits for the last of them.
#[test]
fn an_automation_can_be_described_by_voice() {
    use model::{LiveDictation, Mic};
    let live = |gen: u64, done: bool, text: &str| bridge::FromHost::LiveText { gen, done, result: Ok(text.to_string()) };
    let mut app = demo("automation-check");
    app.prompt.replace_text("half a thought");
    app.new_automation();
    assert!(app.describing());
    // As the microphone button leaves it once the recorder runs.
    app.mic_describe = true;
    app.live = Some(LiveDictation { gen: 1, start: 0, shown: String::new() });
    app.apply(live(1, false, "every five minutes"));
    app.apply(live(1, false, "Every five minutes, check CI"));
    assert_eq!(app.draft.describe.text, "Every five minutes, check CI");
    assert_eq!(app.prompt.text, "half a thought", "the message box is left alone");
    // Set Up while the last words are on their way: it waits, then goes with all of them.
    app.mic = Mic::Transcribing;
    app.describe_automation();
    assert!(app.send_after_dictation && app.auto_open);
    app.apply(live(1, true, "Every five minutes, check CI on main and fix it if it failed."));
    assert!(!app.auto_open && matches!(app.mic, Mic::Idle) && !app.send_after_dictation);
    assert_eq!(app.draft.describe.text, "Every five minutes, check CI on main and fix it if it failed.");
    assert_eq!(app.prompt.text, "half a thought");

    // A recording that is transcribed afterwards (an older host) lands there too.
    app.new_automation();
    app.mic_describe = true;
    app.mic = Mic::Transcribing;
    app.apply(bridge::FromHost::Transcribed(Ok("Tidy the changelog every Monday.".into())));
    assert_eq!(app.draft.describe.text, "Tidy the changelog every Monday.");
    assert!(app.auto_open);
    // An existing automation's editor has nothing to describe: dictation is the composer's.
    app.edit_automation("auto_ci");
    assert!(!app.describing());
}

/// The liquid background's slot lies under a session and under Home, from the toolbar to the
/// window's foot; the list screens and Settings have none, and its switch takes it away.
#[test]
fn the_liquid_background_lies_under_sessions_and_home() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app().headless_runtime((1280.0, 1000.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            s.bridge = None;
            // Not this computer's prefs: the switch below must not write them, nor an
            // earlier write decide what shows here.
            s.save_prefs = false;
            s.liquid = true;
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    // The slot's record, as the compositor finds it: rect in device pixels over their scale.
    let slot = |ui: &rune::Runtime<model::App>| {
        ui.instances.iter().find(|i| i.params[1] == rune::render::KIND_EFFECT && i.border[0] as u32 == crate::liquid::MARK).map(|i| i.rect.map(|v| v / i.params[3]))
    };
    for look in [Look::Mac, Look::Gnome] {
        for scene in ["session", "home-numbers", "home", "offline-home"] {
            let ui = open(scene, look);
            let [x, y, w, h] = slot(&ui).unwrap_or_else(|| panic!("{look:?} {scene}: no liquid"));
            assert!(x > 100.0 && y > 30.0, "{look:?} {scene}: beside the sidebar, under the toolbar, not at {x}, {y}");
            assert!(w > 300.0 && (y + h - 1000.0).abs() < 1.0, "{look:?} {scene}: down to the window's foot, not {w} wide to {}", y + h);
        }
        for scene in ["automations", "settings-general", "settings-workspaces"] {
            assert!(slot(&open(scene, look)).is_none(), "{look:?} {scene}: no liquid here");
        }
        assert!(open("settings-general", look).find("liquid-switch").is_some(), "{look:?}: Settings has its switch");
        let mut ui = open("session", look);
        ui.update(|s, _| s.set_liquid(false));
        ui.frame(0.016);
        assert!(slot(&ui).is_none() && ui.find("transcript").is_some(), "{look:?}: off, the session is as it was");
    }
}
