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
fn memory_lists_searches_and_sends_the_right_calls() {
    use crate::memory::MemTag;
    let mut app = demo("memory");
    assert_eq!(crate::memory::summary(&app), "relay · 3 memories · 3 suggestions");
    assert_eq!(app.mem.open_count(), 4, "relay's three and demo's one");
    let last = |app: &model::App| app.mem.calls.last().cloned().unwrap();

    // Opening the screen lists the workspace's memories and asks for its suggestions.
    app.open_memory(Some("ws_relay"));
    assert!(app.mem.calls.contains(&(m::MEMORY_LIST, json!({"workspace_id": "ws_relay"}))), "{:?}", app.mem.calls);
    assert_eq!(last(&app), (m::MEMORY_PROPOSALS, json!({"workspace_id": "ws_relay"})));

    // The search goes once typing pauses, with the query.
    let t0 = Instant::now();
    app.mem.search.replace_text("apns key");
    app.memory_search_edited(t0);
    assert!(app.memory_search_if_due(t0 + Duration::from_millis(100)).is_some());
    let before = app.mem.calls.len();
    assert_eq!(app.memory_search_if_due(t0 + Duration::from_secs(1)), None);
    assert_eq!(app.mem.calls.len(), before + 1);
    assert_eq!(last(&app), (m::MEMORY_LIST, json!({"workspace_id": "ws_relay", "query": "apns key"})));
    app.set_memory_include_old(true);
    assert_eq!(last(&app), (m::MEMORY_LIST, json!({"workspace_id": "ws_relay", "query": "apns key", "include_old": true})));
    // Only the latest search's answer is shown: the first list asked is long out of date.
    let one = app.mem.list.iter().find(|x| x.memory_id == "mem_push").cloned().unwrap();
    app.apply(memory_reply(MemTag::List(1), Ok(json!([]))));
    assert!(!app.mem.list.is_empty(), "an older answer is dropped");
    app.apply(memory_reply(MemTag::List(app.mem.gen), Ok(json!([one.clone()]))));
    assert_eq!(app.mem.list.iter().map(|x| x.memory_id.as_str()).collect::<Vec<_>>(), ["mem_push"], "the newest answer is");
    app.mem.list.clear();
    app.mem.search.replace_text("");
    app.set_memory_include_old(false);

    // Accept, Reject, and Edit then Accept each resolve the suggestion as asked.
    app.resolve_proposal("prop_clap", true);
    assert_eq!(last(&app), (m::MEMORY_RESOLVE, json!({"proposal_id": "prop_clap", "accept": true})));
    let n = app.mem.calls.len();
    app.resolve_proposal("prop_clap", true);
    assert_eq!(app.mem.calls.len(), n, "once while it's on its way");
    let mut made = one.clone();
    made.memory_id = "mem_clap".into();
    made.text = "The CLI uses clap 5's derive API; builder code is gone.".into();
    app.apply(memory_reply(MemTag::Resolved { proposal_id: "prop_clap".into(), workspace_id: "ws_relay".into() }, Ok(serde_json::to_value(&made).unwrap())));
    assert!(app.mem.proposals["ws_relay"].iter().all(|p| p.proposal_id != "prop_clap"));
    assert!(app.mem.list.iter().any(|x| x.memory_id == "mem_clap"), "the new memory is listed");
    assert_eq!(app.mem.open_count(), 3);
    app.resolve_proposal("prop_tmp", false);
    assert_eq!(last(&app), (m::MEMORY_RESOLVE, json!({"proposal_id": "prop_tmp", "accept": false})));
    app.edit_proposal("prop_ci");
    assert_eq!(app.mem.edit_text.text, "macOS CI runs on main, with the macos label, or when desktop/ changes.");
    app.mem.edit_text.replace_text("macOS CI runs on main or with the macos label.");
    app.pick_memory_kind("decision");
    app.save_memory_edit();
    assert_eq!(
        last(&app),
        (m::MEMORY_RESOLVE, json!({"proposal_id": "prop_ci", "accept": true, "text": "macOS CI runs on main or with the macos label.", "why": "Desktop regressions slipped through on Linux-only runs.", "kind": "decision"}))
    );
    assert!(app.mem.editing.is_none());
    // A refusal says so, and the suggestions are fetched again.
    app.apply(memory_reply(MemTag::Resolved { proposal_id: "prop_ci".into(), workspace_id: "ws_relay".into() }, Err(agenthost_proto::jsonrpc::RpcError::internal("that memory changed"))));
    assert!(app.error.as_deref().is_some_and(|e| e.contains("that memory changed")));
    assert_eq!(last(&app), (m::MEMORY_PROPOSALS, json!({"workspace_id": "ws_relay"})));
    app.error = None;

    // Pin, retire, edit, add and delete.
    app.set_memory_pinned("mem_nextest", true);
    assert_eq!(last(&app), (m::MEMORY_UPDATE, json!({"memory_id": "mem_nextest", "pinned": true})));
    app.set_memory_retired("mem_nextest", true);
    assert_eq!(last(&app), (m::MEMORY_RETIRE, json!({"memory_id": "mem_nextest", "retired": true})));
    app.mem.list = demo("memory").mem.list;
    app.edit_memory("mem_ci");
    app.mem.edit_why.replace_text("It's slow.");
    app.save_memory_edit();
    assert_eq!(last(&app), (m::MEMORY_UPDATE, json!({"memory_id": "mem_ci", "text": "macOS CI runs only on main or with the macos label.", "why": "It's slow.", "kind": "convention"})));
    app.new_memory();
    app.save_memory_edit();
    assert_eq!(last(&app).0, m::MEMORY_UPDATE, "a blank memory isn't saved");
    app.mem.edit_text.replace_text("Releases are cut on Fridays.");
    app.save_memory_edit();
    assert_eq!(last(&app), (m::MEMORY_CREATE, json!({"workspace_id": "ws_relay", "text": "Releases are cut on Fridays.", "why": "", "kind": "fact"})));
    app.delete_memory("mem_ci");
    assert_eq!(app.mem.confirm_delete.as_deref(), Some("mem_ci"), "Delete asks first");
    assert_eq!(last(&app).0, m::MEMORY_CREATE);
    app.delete_memory("mem_ci");
    assert_eq!(last(&app), (m::MEMORY_DELETE, json!({"memory_id": "mem_ci"})));
    assert!(app.mem.list.iter().all(|x| x.memory_id != "mem_ci"));

    // New suggestions elsewhere: fetched, with a toast that opens them.
    app.apply(memory_changed(MemoryChanged { workspace_id: "ws_demo".into(), memory_id: None, memory: None, removed: false, proposals_changed: true }));
    assert_eq!(last(&app), (m::MEMORY_PROPOSALS, json!({"workspace_id": "ws_demo"})));
    let mut list = app.mem.proposals["ws_demo"].clone();
    app.apply(memory_reply(MemTag::Proposals("ws_demo".into()), Ok(serde_json::to_value(&list).unwrap())));
    app.flush_messages(Instant::now());
    assert!(app.toasts.is_empty(), "nothing new: no toast: {:?}", app.toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    let mut fresh = list[0].clone();
    fresh.proposal_id = "prop_new".into();
    list.push(fresh);
    app.apply(memory_reply(MemTag::Proposals("ws_demo".into()), Ok(serde_json::to_value(&list).unwrap())));
    assert_eq!(app.mem.open_count(), 4);
    let toast = app.toasts.last().expect("a toast for the new suggestion");
    assert_eq!(toast.text, "A memory suggestion for demo: review them in Memory.");
    assert_eq!(toast.action, Some(model::ToastAction::ShowMemory("ws_demo".into())));
}

#[test]
fn undo_deletes_an_agents_save_and_the_chip_counts_memories() {
    use crate::memory::{chip_text, used_at, MemTag};
    let mut app = demo("memory-session");
    let events = app.transcripts["ses_1"].events.clone();
    assert_eq!(used_at(&events), Some((2, MemoryUsed { included: 12, total: 20 })));
    assert_eq!(chip_text(MemoryUsed { included: 12, total: 20 }), "Workspace memory · 12 of 20");
    assert_eq!(chip_text(MemoryUsed { included: 7, total: 7 }), "Workspace memory · 7");
    // A session that got none has no chip.
    assert_eq!(used_at(&demo("session").transcripts["ses_1"].events), None);
    // The save's card knows which memory it made.
    let call = events.iter().find(|e| e.kind == EventType::ToolCall && e.payload["name"] == "memory_save").unwrap();
    let result = events.iter().find(|e| e.kind == EventType::ToolResult && e.payload["tool_call_id"] == "mcp_save");
    assert_eq!(crate::memory::saved_memory(&call.payload, result).as_deref(), Some("mem_staging"));
    assert_eq!(crate::memory::saved_memory(&call.payload, None), None, "not while it runs");

    app.undo_memory_save("mem_staging");
    assert_eq!(app.mem.calls, vec![(m::MEMORY_DELETE, json!({"memory_id": "mem_staging"}))]);
    app.undo_memory_save("mem_staging");
    assert_eq!(app.mem.calls.len(), 1, "once");
    // A failure says so and Undo can be tried again.
    app.apply(memory_reply(MemTag::Undo("mem_staging".into()), Err(agenthost_proto::jsonrpc::RpcError::internal("no such memory"))));
    assert!(app.error.as_deref().is_some_and(|e| e.starts_with("Could not undo the save")));
    assert!(!app.mem.undone.contains("mem_staging"));
    app.undo_memory_save("mem_staging");
    app.apply(memory_reply(MemTag::Undo("mem_staging".into()), Ok(json!({}))));
    assert!(app.mem.undone.contains("mem_staging"));
    app.undo_memory_save("mem_staging");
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
            &["nav-memory", "memory-ws-list", "memory-ws-ws_relay", "memory-ws-ws_demo", "new-memory", "memory-proposals", "proposal-prop_clap", "proposal-accept-prop_clap", "proposal-edit-prop_clap", "proposal-reject-prop_clap", "proposal-target-prop_ci", "proposal-target-prop_tmp", "memory-search", "memory-old-box", "memory-list", "memory-mem_push", "memory-pin-mem_push", "memory-edit-mem_push", "memory-retire-mem_push", "memory-delete-mem_push", "proposal-session-prop_clap"],
            &["memory-mem_ci_old", "memory-mem_tmp", "proposal-edit-prop_tmp", "memory-empty"],
        ),
        ("memory-old", &["memory-mem_ci_old", "memory-mem_tmp", "memory-retire-mem_tmp"], &["memory-retire-mem_ci_old"]),
        ("memory-edit", &["memory-editor", "memory-edit-text", "memory-edit-why", "mem-kind", "memory-edit-save", "memory-edit-cancel"], &["memory-edit-mem_ci"]),
        ("memory-edit-proposal", &["memory-editor", "memory-edit-save"], &["proposal-accept-prop_clap"]),
        ("memory-new", &["memory-new", "memory-editor"], &[]),
        ("memory-confirm-delete", &["delete-memory-alert", "confirm-delete-memory"], &[]),
        ("memory-empty", &["memory-empty", "empty-new-memory"], &["memory-list", "memory-proposals"]),
        ("memory-no-match", &["memory-no-match", "memory-search-clear"], &["memory-empty"]),
        ("memory-old-host", &[], &["nav-memory", "memory-ws-list"]),
        ("memory-session", &["memory-chip-2", "memory-undo-mem_staging", "memory-undo-line-mem_staging"], &["memory-undone-mem_staging"]),
        ("memory-session-undone", &["memory-undone-mem_staging"], &["memory-undo-mem_staging"]),
        ("settings-workspace-memory", &["ws_relay-memory", "ws_relay-memory-suggest"], &[]),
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
        // Accept and Reject resolve the suggestion; Edit opens it in the editor.
        click(&mut ui, "proposal-accept-prop_clap");
        assert!(sent(&mut ui, m::MEMORY_RESOLVE, json!({"proposal_id": "prop_clap", "accept": true})), "{look:?}");
        click(&mut ui, "proposal-reject-prop_tmp");
        assert!(sent(&mut ui, m::MEMORY_RESOLVE, json!({"proposal_id": "prop_tmp", "accept": false})), "{look:?}");
        click(&mut ui, "proposal-edit-prop_ci");
        assert!(state(&mut ui, &|s| s.mem.editing == Some(crate::memory::Editing::Proposal("prop_ci".into()))), "{look:?}");
        click(&mut ui, "memory-edit-save");
        assert!(state(&mut ui, &|s| s.mem.calls.last().is_some_and(|(mm, p)| *mm == m::MEMORY_RESOLVE && p["proposal_id"] == "prop_ci" && p["text"].is_string())), "{look:?}");
        // Pin, and Delete after its question.
        click(&mut ui, "memory-pin-mem_ci");
        assert!(sent(&mut ui, m::MEMORY_UPDATE, json!({"memory_id": "mem_ci", "pinned": true})), "{look:?}");
        click(&mut ui, "memory-delete-mem_nextest");
        click(&mut ui, "confirm-delete-memory");
        assert!(sent(&mut ui, m::MEMORY_DELETE, json!({"memory_id": "mem_nextest"})), "{look:?}");
        // Show replaced and retired lists them again, old ones too.
        click(&mut ui, "memory-old-box");
        assert!(sent(&mut ui, m::MEMORY_LIST, json!({"workspace_id": "ws_relay", "include_old": true})), "{look:?}");
        // Typing in the search asks the host once it pauses; Return asks at once.
        click(&mut ui, "memory-search-field");
        ui.update(|s, _| s.mem.search.replace_text("apns"));
        ui.key(rune::KeyEvent { key: rune::Key::Enter, mods: rune::Mods::default() });
        ui.frame(0.016);
        assert!(sent(&mut ui, m::MEMORY_LIST, json!({"workspace_id": "ws_relay", "query": "apns", "include_old": true})), "{look:?}");
        // Another workspace shows its own.
        click(&mut ui, "memory-ws-ws_demo");
        assert!(sent(&mut ui, m::MEMORY_PROPOSALS, json!({"workspace_id": "ws_demo"})), "{look:?}");
        assert!(state(&mut ui, &|s| s.mem.ws.as_deref() == Some("ws_demo")));
        assert!(ui.find("proposal-prop_demo").is_some());
    }
    // In a session: the chip opens the workspace's memory; Undo deletes the save.
    let mut ui = open("memory-session", Look::Gnome);
    click(&mut ui, "memory-undo-mem_staging");
    assert!(sent(&mut ui, m::MEMORY_DELETE, json!({"memory_id": "mem_staging"})));
    click(&mut ui, "memory-chip-2");
    assert!(state(&mut ui, &|s| s.screen == Screen::Memory && s.mem.ws.as_deref() == Some("ws_relay")));
}
