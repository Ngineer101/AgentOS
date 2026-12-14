use super::*;
use crate::bridge;
use crate::model::{self, Screen};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use serde_json::json;
use std::time::{Duration, Instant};

// ---- notes -------------------------------------------------------------------------------

fn note_changed(ch: NoteChanged) -> bridge::FromHost {
    bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: agenthost_proto::methods::N_NOTE_CHANGED.into(), params: serde_json::to_value(ch).unwrap() })
}

#[test]
fn notes_follow_the_host_but_keep_unsaved_edits() {
    let mut app = demo("notes");
    assert_eq!(app.notes.iter().map(|n| n.note_id.as_str()).collect::<Vec<_>>(), ["note_rate", "note_oauth", "note_icons", "note_flaky"], "open newest first, then done");
    assert_eq!(crate::notes::summary(&app), "3 open notes");
    assert!(!app.note_dirty());
    // Changed on the phone while shown here, unedited: the editor shows the new text.
    let mut n = app.note("note_rate").unwrap().clone();
    n.text = "Rate-limit pairing attempts\nPer device key.".into();
    app.apply(note_changed(NoteChanged { note_id: n.note_id.clone(), note: Some(n.clone()), removed: false }));
    assert_eq!(app.note_edit.text, "Rate-limit pairing attempts\nPer device key.");
    assert!(!app.note_dirty());
    // Edited here first: the edit stays, still unsaved.
    app.note_edit.replace_text("Rate-limit pairing attempts\nPer device key, 5 a minute.");
    n.text = "Something else".into();
    app.apply(note_changed(NoteChanged { note_id: n.note_id.clone(), note: Some(n.clone()), removed: false }));
    assert_eq!(app.note_edit.text, "Rate-limit pairing attempts\nPer device key, 5 a minute.");
    assert!(app.note_dirty());
    // Picking another note saves it (shown at once) and shows the other.
    app.select_note("note_icons");
    assert_eq!(app.note("note_rate").unwrap().text, "Rate-limit pairing attempts\nPer device key, 5 a minute.");
    assert_eq!(app.note_edit.text, "Try a darker app icon\nGlass rim, no green.");
    // Trailing space and blank lines alone aren't a change; a blank note isn't saved.
    app.note_edit.replace_text("Try a darker app icon\nGlass rim, no green.\n\n  ");
    assert!(!app.note_dirty());
    app.note_edit.replace_text("   \n");
    assert!(!app.note_dirty());
    // Done moves it after the open ones; deleted elsewhere, it leaves the editor.
    app.set_note_done("note_rate", true);
    assert_eq!(app.notes.iter().map(|n| n.note_id.as_str()).collect::<Vec<_>>(), ["note_oauth", "note_icons", "note_rate", "note_flaky"], "done ones last, the latest done first");
    app.apply(note_changed(NoteChanged { note_id: "note_icons".into(), note: None, removed: true }));
    assert!(app.note("note_icons").is_none() && app.sel_note.is_none() && app.note_edit.text.is_empty());
    // Delete asks first.
    app.delete_note("note_oauth");
    assert!(app.note("note_oauth").is_some() && app.confirm_delete_note.as_deref() == Some("note_oauth"));
    app.delete_note("note_oauth");
    assert!(app.note("note_oauth").is_none() && app.confirm_delete_note.is_none());
}

#[test]
fn a_new_note_is_adopted_once_saved() {
    let mut app = demo("notes-new");
    assert_eq!(app.new_note_ws.as_deref(), Some("ws_demo"));
    assert!(app.note_dirty());
    app.save_note();
    assert!(app.note_saving);
    // A second Save before the answer sends nothing more.
    app.save_note();
    let saved = Note { note_id: "note_new".into(), workspace_id: "ws_demo".into(), text: "Show the relay's latency in Settings\nNext to Connected.".into(), done_at: None, session_ids: vec![], created_at: crate::view::now_ms(), updated_at: crate::view::now_ms() };
    let gen = app.note_gen;
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::NoteSaved { new_gen: Some(gen) }, result: Ok(serde_json::to_value(&saved).unwrap()) });
    assert!(!app.note_saving && app.new_note_ws.is_none());
    assert_eq!(app.sel_note.as_deref(), Some("note_new"));
    assert!(!app.note_dirty());
    // An answer for a new note begun before this one only adds it to the list.
    app.new_note(Some("ws_relay"));
    let old = Note { note_id: "note_late".into(), text: "Late".into(), ..saved };
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::NoteSaved { new_gen: Some(gen) }, result: Ok(serde_json::to_value(&old).unwrap()) });
    assert!(app.note("note_late").is_some());
    assert_eq!(app.new_note_ws.as_deref(), Some("ws_relay"), "still writing the new one");
}

#[test]
fn deleting_previous_note_does_not_wipe_unsaved_new_note() {
    let mut app = demo("notes");
    assert_eq!(app.sel_note.as_deref(), Some("note_rate"));
    app.new_note(Some("ws_demo"));
    assert!(app.sel_note.is_none());
    app.note_edit.replace_text("Brand new unsaved draft");
    // Delete the previously selected note (two-step confirm).
    app.delete_note("note_rate");
    app.delete_note("note_rate");
    assert_eq!(app.new_note_ws.as_deref(), Some("ws_demo"));
    assert_eq!(app.note_edit.text, "Brand new unsaved draft");
}

#[test]
fn start_session_from_a_note_fills_the_composer() {
    let mut app = demo("notes-start");
    assert!(app.new_open);
    assert_eq!(app.new_ws.as_deref(), Some("ws_relay"));
    assert_eq!(app.start_note.as_ref().map(|(id, ws, _)| (id.as_str(), ws.as_str())), Some(("note_rate", "ws_relay")));
    let text = app.start_note.as_ref().unwrap().2.clone();
    assert!(text.starts_with("Rate-limit pairing attempts\n"));
    // Another New Session forgets the note.
    let mut other = demo("notes-start");
    other.open_new_session(false);
    assert!(other.start_note.is_none());
    // The host's answer opens the session with the note waiting in the composer.
    let mut s = app.session("ses_3").unwrap().clone();
    s.session_id = "ses_from_note".into();
    s.title = None;
    app.apply(bridge::FromHost::Reply { tag: bridge::Tag::SessionFromNote(text.clone()), result: Ok(serde_json::to_value(&s).unwrap()) });
    assert_eq!(app.screen, Screen::Session("ses_from_note".into()));
    assert_eq!(app.prompt.text, text);
}

/// The Notes screens lay out in both looks, and clicking through them does what it says.
#[test]
fn note_screens_lay_out_and_click_through() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1200.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let scenes: [(&str, &[&str], &[&str]); 6] = [
        ("notes", &["nav-notes", "note-list", "note-group-ws_relay", "note-new-ws_relay", "note-note_rate", "note-done-note_rate", "note-text", "note-save", "note-start", "note-toggle-done", "delete-note", "note-sessions", "show-done"], &["note-note_flaky"]),
        ("notes-session", &["note-session-ses_2", "note-note_flaky"], &[]),
        ("notes-new", &["note-row-new", "note-ws", "note-save", "note-group-ws_demo"], &["note-start"]),
        ("notes-start", &["new-session", "start-session"], &[]),
        ("notes-confirm-delete", &["delete-note-alert", "confirm-delete-note"], &[]),
        ("notes-old-host", &[], &["nav-notes", "note-list"]),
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
    let mut ui = open("notes", Look::Gnome);
    // Another note shows in the editor; its session opens; the sidebar brings Notes back.
    click(&mut ui, "note-note_oauth");
    assert!(state(&mut ui, &|s| s.sel_note.as_deref() == Some("note_oauth") && s.note_edit.text.starts_with("Refresh OAuth")));
    click(&mut ui, "note-session-ses_2");
    assert!(state(&mut ui, &|s| s.screen == Screen::Session("ses_2".into())));
    click(&mut ui, "nav-notes");
    assert!(state(&mut ui, &|s| s.screen == Screen::Notes && s.sel_note.as_deref() == Some("note_oauth")));
    // Its checkbox marks it done: it leaves the list until done ones are shown.
    click(&mut ui, "note-done-note_oauth");
    assert!(state(&mut ui, &|s| s.note("note_oauth").is_some_and(|n| n.done_at.is_some())));
    assert!(ui.find("note-note_oauth").is_none());
    click(&mut ui, "show-done-box");
    assert!(ui.find("note-note_oauth").is_some() && ui.find("note-note_flaky").is_some());
    // A workspace's "+" starts a new note there; Start Session opens the sheet on the note's workspace.
    click(&mut ui, "note-new-ws_relay");
    assert!(state(&mut ui, &|s| s.new_note_ws.as_deref() == Some("ws_relay") && s.note_edit.text.is_empty()));
    assert!(ui.find("note-row-new").is_some());
    // Return in the note starts a new line.
    click(&mut ui, "note-text");
    ui.update(|s, _| s.note_edit.replace_text("Idea"));
    ui.frame(0.016);
    ui.key(rune::KeyEvent { key: rune::Key::Enter, mods: rune::Mods::default() });
    ui.frame(0.016);
    assert!(state(&mut ui, &|s| s.note_edit.text == "Idea\n"), "Return breaks the line");
    click(&mut ui, "note-note_rate");
    click(&mut ui, "note-start");
    assert!(state(&mut ui, &|s| s.new_open && s.start_note.as_ref().is_some_and(|(id, _, _)| id == "note_rate")));
}

// ---- workspace memory ------------------------------------------------------------------

fn memory_changed(ch: MemoryChanged) -> bridge::FromHost {
    bridge::FromHost::Note(agenthost_proto::jsonrpc::Notification { jsonrpc: "2.0".into(), method: m::N_MEMORY_CHANGED.into(), params: serde_json::to_value(ch).unwrap() })
}

fn memory_reply(tag: crate::memory::MemTag, result: Result<serde_json::Value, agenthost_proto::jsonrpc::RpcError>) -> bridge::FromHost {
    bridge::FromHost::Reply { tag: bridge::Tag::Memory(tag), result }
}

#[test]
fn memory_pages_history_and_sends_the_right_calls() {
    use crate::memory::{MemTab, MemTag};
    let mut app = demo("memory");
    assert_eq!(crate::memory::summary(&app), "relay · Brief · 2 topics");
    let last = |app: &model::App| app.mem.calls.last().cloned().unwrap();

    // Opening the screen fetches pages for the workspace.
    app.open_memory(Some("ws_relay"));
    assert_eq!(last(&app), (m::MEMORY_PAGES, json!({"workspace_id": "ws_relay"})));

    // Search is debounced and sends the query.
    let t0 = Instant::now();
    app.mem.search.replace_text("apns key");
    app.memory_search_edited(t0);
    assert!(app.memory_search_if_due(t0 + Duration::from_millis(100)).is_some());
    assert_eq!(app.memory_search_if_due(t0 + Duration::from_secs(1)), None);
    assert_eq!(last(&app), (m::MEMORY_PAGES, json!({"workspace_id": "ws_relay", "query": "apns key"})));
    // Stale generation replies are dropped.
    app.apply(memory_reply(MemTag::Pages(1), Ok(serde_json::to_value(MemoryPagesResult::default()).unwrap())));
    assert!(app.mem.pages.brief.is_some(), "stale search answer is dropped");
    app.mem.search.replace_text("");

    // Edit Brief, create Topic, delete Topic (asks first), consolidate now, and revert in History.
    app.edit_memory_brief();
    app.mem.edit_body.replace_text("- Updated brief rule");
    app.save_memory_edit();
    assert_eq!(
        last(&app),
        (
            m::MEMORY_PAGE_SAVE,
            json!({"workspace_id": "ws_relay", "slug": "brief", "title": "Brief", "summary": "", "body": "- Updated brief rule", "expected_version": 3})
        )
    );

    app.new_memory_topic();
    app.save_memory_edit();
    assert_eq!(last(&app).0, m::MEMORY_PAGE_SAVE, "blank topic is not sent");
    app.mem.edit_title.replace_text("Releases");
    app.mem.edit_summary.replace_text("Release cadence");
    app.mem.edit_body.replace_text("Releases happen on Fridays.");
    app.save_memory_edit();
    assert_eq!(
        last(&app),
        (
            m::MEMORY_PAGE_SAVE,
            json!({"workspace_id": "ws_relay", "slug": "Releases", "title": "Releases", "summary": "Release cadence", "body": "Releases happen on Fridays."})
        )
    );

    app.delete_memory_page("testing-ci");
    assert_eq!(app.mem.confirm_delete.as_deref(), Some("testing-ci"));
    app.delete_memory_page("testing-ci");
    assert_eq!(last(&app), (m::MEMORY_PAGE_DELETE, json!({"workspace_id": "ws_relay", "slug": "testing-ci"})));

    app.consolidate_memory_now();
    assert_eq!(last(&app), (m::MEMORY_CONSOLIDATE, json!({"workspace_id": "ws_relay"})));

    app.set_memory_tab(MemTab::History);
    assert_eq!(last(&app), (m::MEMORY_REVISIONS, json!({"workspace_id": "ws_relay", "limit": 50})));
    app.revert_memory_revision("mrev_con1");
    assert_eq!(last(&app), (m::MEMORY_REVERT, json!({"revision_id": "mrev_con1"})));

    // MemoryChanged refreshes quietly without spawning any toast.
    app.apply(memory_changed(MemoryChanged { workspace_id: "ws_relay".into(), revision_id: Some("mrev_new".into()), consolidating: false }));
    assert!(app.toasts.is_empty());
}

#[test]
fn undo_reverts_an_agents_write_and_the_chip_describes_notebook() {
    use crate::memory::{chip_text, used_at, MemTag};
    let mut app = demo("memory-session");
    let events = app.transcripts["ses_1"].events.clone();
    assert_eq!(used_at(&events), Some((2, MemoryUsed { brief: true, topics: 2, included: 0, total: 0 })));
    assert_eq!(chip_text(MemoryUsed { brief: true, topics: 2, included: 0, total: 0 }), "Workspace memory · Brief + 2 topics");
    assert_eq!(chip_text(MemoryUsed { brief: true, topics: 0, included: 0, total: 0 }), "Workspace memory · Brief");
    assert_eq!(chip_text(MemoryUsed { brief: false, topics: 1, included: 0, total: 0 }), "Workspace memory · 1 topic");
    assert_eq!(used_at(&demo("session").transcripts["ses_1"].events), None);

    let call = events.iter().find(|e| e.kind == EventType::ToolCall && e.payload["name"] == "memory_write").unwrap();
    let result = events.iter().find(|e| e.kind == EventType::ToolResult && e.payload["tool_call_id"] == "mcp_write");
    assert_eq!(crate::memory::saved_revision(&call.payload, result).as_deref(), Some("mrev_staging"));
    assert_eq!(crate::memory::saved_revision(&call.payload, None), None, "not while it runs");

    app.undo_memory_write("mrev_staging");
    assert_eq!(app.mem.calls, vec![(m::MEMORY_REVERT, json!({"revision_id": "mrev_staging"}))]);
    app.undo_memory_write("mrev_staging");
    assert_eq!(app.mem.calls.len(), 1, "once");
    app.apply(memory_reply(MemTag::Undo("mrev_staging".into()), Err(agenthost_proto::jsonrpc::RpcError::internal("already reverted"))));
    assert!(app.error.as_deref().is_some_and(|e| e.starts_with("Could not undo")));
    assert!(!app.mem.undone.contains("mrev_staging"));
    app.undo_memory_write("mrev_staging");
    app.apply(memory_reply(MemTag::Undo("mrev_staging".into()), Ok(json!({}))));
    assert!(app.mem.undone.contains("mrev_staging"));
    app.undo_memory_write("mrev_staging");
    assert_eq!(app.mem.calls.len(), 2, "undone stays undone");
}

/// The Memory screens lay out in both looks, and clicking through them sends what it says.
#[test]
fn memory_screens_lay_out_and_click_through() {
    use crate::look::Look;
    let open = |scene: &'static str, look: Look| {
        let mut ui = crate::app_offline().headless_runtime((1280.0, 1400.0), rune::Env::default());
        let f = crate::demo::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1;
        ui.update(move |s, _| {
            f(s);
            s.look = look;
        });
        ui.frame(0.016);
        ui.frame(0.016);
        ui
    };
    let scenes: [(&str, &[&str], &[&str]); 12] = [
        (
            "memory",
            &["nav-memory", "memory-ws-list", "memory-ws-ws_relay", "memory-ws-ws_demo", "memory-tab-pages", "memory-tab-history", "memory-consolidate", "new-memory-topic", "memory-status", "memory-search", "memory-brief", "memory-edit-brief", "memory-topics-list", "memory-page-architecture-decisions", "memory-page-testing-ci"],
            &["memory-empty"],
        ),
        ("memory-history", &["memory-revisions-list", "memory-rev-mrev_con1", "memory-rev-diff-mrev_con1", "memory-rev-revert-mrev_con1", "memory-rev-mrev_old"], &["memory-rev-revert-mrev_old"]),
        ("memory-edit-brief", &["memory-editor", "memory-edit-body", "memory-edit-save", "memory-edit-cancel"], &["memory-edit-title"]),
        ("memory-edit-topic", &["memory-editor", "memory-edit-title", "memory-edit-summary", "memory-edit-body", "memory-edit-save"], &["memory-edit-slug"]),
        ("memory-new-topic", &["memory-new-topic-editor", "memory-editor", "memory-edit-slug"], &[]),
        ("memory-confirm-delete", &["delete-memory-alert", "confirm-delete-memory"], &[]),
        ("memory-empty", &["memory-empty", "empty-write-brief", "empty-new-topic"], &["memory-topics-list"]),
        ("memory-no-match", &["memory-no-match", "memory-search-clear"], &["memory-empty"]),
        ("memory-old-host", &[], &["nav-memory", "memory-ws-list"]),
        ("memory-session", &["memory-chip-2", "memory-undo-mrev_staging", "memory-undo-line-mrev_staging"], &["memory-undone-mrev_staging"]),
        ("memory-session-undone", &["memory-undone-mrev_staging"], &["memory-undo-mrev_staging"]),
        ("settings-workspace-memory", &["ws_relay-memory", "ws_relay-memory-auto-consolidate"], &[]),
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
    let sent = |ui: &mut rune::Runtime<model::App>, method: &'static str, params: serde_json::Value| state(ui, &move |s| s.mem.calls.last() == Some(&(method, params.clone())));
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = open("memory", look);
        click(&mut ui, "memory-consolidate");
        assert!(sent(&mut ui, m::MEMORY_CONSOLIDATE, json!({"workspace_id": "ws_relay"})), "{look:?}");
        click(&mut ui, "memory-delete-testing-ci");
        click(&mut ui, "confirm-delete-memory");
        assert!(sent(&mut ui, m::MEMORY_PAGE_DELETE, json!({"workspace_id": "ws_relay", "slug": "testing-ci"})), "{look:?}");
        click(&mut ui, "memory-tab-history");
        assert!(sent(&mut ui, m::MEMORY_REVISIONS, json!({"workspace_id": "ws_relay", "limit": 50})), "{look:?}");
        click(&mut ui, "memory-rev-revert-mrev_con1");
        assert!(sent(&mut ui, m::MEMORY_REVERT, json!({"revision_id": "mrev_con1"})), "{look:?}");
        click(&mut ui, "memory-ws-ws_demo");
        assert!(state(&mut ui, &|s| s.mem.ws.as_deref() == Some("ws_demo")));
    }
    // In a session: the chip opens the workspace's memory; Undo reverts the revision.
    let mut ui = open("memory-session", Look::Gnome);
    click(&mut ui, "memory-undo-mrev_staging");
    assert!(sent(&mut ui, m::MEMORY_REVERT, json!({"revision_id": "mrev_staging"})));
    click(&mut ui, "memory-chip-2");
    assert!(state(&mut ui, &|s| s.screen == Screen::Memory && s.mem.ws.as_deref() == Some("ws_relay")));
}
