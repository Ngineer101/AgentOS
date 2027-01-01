//! UI & model integration tests for rich chat blocks (steps, chips, summary,
//! compare, Mermaid diagrams, callouts, details), upgraded `ask_decision` cards
//! (multi-select, Other, multi-question, resolved cards), and session message /
//! section pinning across both macOS and GNOME looks.

use super::*;
use crate::look::Look;
use crate::model::{PanelTab, Screen};
use agenthost_proto::*;
use serde_json::json;

fn has_key(ui: &mut rune::Runtime<model::App>, key: &str) -> bool {
    ui.frame(0.016);
    ui.find(key).is_some()
}

fn click_key(ui: &mut rune::Runtime<model::App>, key: &str) {
    ui.frame(0.016);
    let (x, y) = ui
        .find(key)
        .unwrap_or_else(|| panic!("expected element key '{key}' to be on screen"));
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.016);
    ui.frame(0.016);
}

#[test]
fn rich_chat_blocks_and_mermaid_lightbox_work_on_both_looks() {
    let rich_reply = "\
## Deploy Checklist

> [!TIP]
> Pin this section so you can keep it open while running follow-up commands.

```steps
title: Release Verification
- [x] Run cargo clippy
- [ ] Verify iOS contract fixtures | Ensures protocol lockstep
```

```summary
title: Build Status
Rust: Passing | ok
iOS: Ready | accent | v39
```

```compare
### SQLite (Recommended)
Local single-file storage with zero ops.
+ Zero external daemon
- Single-writer lock

### Postgres
External relational service.
+ Concurrent writers
- Extra deployment step
```

```mermaid
flowchart LR
  A[Host] --> B[Desktop]
  A --> C[iOS]
```

```chips
- Run tests | Run the full test suite now
- Ship it
```";

    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("review", look, (1360.0, 900.0));
        ui.update(|s, _| {
            s.decisions.clear();
            s.approvals.clear();
            s.screen = Screen::Session("ses_1".into());
            let tr = s.transcripts.entry("ses_1".into()).or_default();
            tr.events = vec![
                Event {
                    session_id: "ses_1".into(),
                    seq: 1,
                    kind: EventType::Prompt,
                    payload: json!({ "text": "Walk me through the release steps" }),
                    ts: 1_000,
                },
                Event {
                    session_id: "ses_1".into(),
                    seq: 2,
                    kind: EventType::AgentMessage,
                    payload: json!({ "text": rich_reply }),
                    ts: 2_000,
                },
            ];
            tr.last_seq = 2;
        });

        assert!(has_key(&mut ui, "rich-steps-0"), "{look:?}: steps card rendered");
        assert!(has_key(&mut ui, "rich-summary-1"), "{look:?}: summary card rendered");
        assert!(has_key(&mut ui, "rich-compare-2"), "{look:?}: compare cards rendered");
        assert!(has_key(&mut ui, "diagram-expand-3"), "{look:?}: mermaid diagram expand button rendered");
        assert!(has_key(&mut ui, "rich-chips-4"), "{look:?}: quick-reply chips rendered");

        // Local-only checkbox toggle on step 2 works without host RPC.
        assert!(ui_state(&mut ui, |s| s.step_checks.is_empty()));
        click_key(&mut ui, "step-item-f0-1");
        assert!(ui_state(&mut ui, |s| {
            s.step_checks.get("ses_1:2:f0:1") == Some(&true)
        }), "{look:?}: step checkbox toggled locally");

        // Expand Mermaid diagram into fullscreen lightbox and close it.
        click_key(&mut ui, "diagram-expand-3");
        assert!(has_key(&mut ui, "diagram-viewer"), "{look:?}: diagram lightbox opens");
        click_key(&mut ui, "diagram-viewer-close");
        assert!(!has_key(&mut ui, "diagram-viewer"), "{look:?}: diagram lightbox closes");

        // Clicking a quick-reply chip queues the prompt immediately.
        click_key(&mut ui, "rich-chip-4-0");
        assert!(ui_state(&mut ui, |s| {
            s.transcripts
                .get("ses_1")
                .is_some_and(|tr| tr.pending.iter().any(|p| p.payload["text"].as_str() == Some("Run the full test suite now")))
        }), "{look:?}: quick-reply chip dispatched its prompt");
    }
}

#[test]
fn upgraded_decision_multi_select_other_and_resolved_card() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("review", look, (1360.0, 900.0));
        ui.update(|s, _| {
            s.approvals.clear();
            s.screen = Screen::Session("ses_1".into());
            s.decisions = vec![AgentDecision {
                decision_id: "dec_multi".into(),
                session_id: "ses_1".into(),
                title: "Which components should we include?".into(),
                summary: "Pick all that apply or specify your own.".into(),
                options: vec![
                    DecisionOption {
                        id: "steps".into(),
                        label: "Checklists".into(),
                        summary: "Interactive steps".into(),
                        recommended: true,
                        impact: vec!["UI".into()],
                        files: vec!["desktop/src/rich.rs".into()],
                    },
                    DecisionOption {
                        id: "mermaid".into(),
                        label: "Diagrams".into(),
                        summary: "Mermaid rendering".into(),
                        recommended: false,
                        impact: vec!["Desktop".into(), "iOS".into()],
                        files: vec![],
                    },
                ],
                multi_select: true,
                allow_other: true,
                questions: vec![],
                created_at: 1_000,
            }];
            let tr = s.transcripts.entry("ses_1".into()).or_default();
            tr.events = vec![
                Event {
                    session_id: "ses_1".into(),
                    seq: 1,
                    kind: EventType::DecisionRequested,
                    payload: json!({
                        "decision_id": "dec_old",
                        "title": "Pin persistence",
                    }),
                    ts: 100,
                },
                Event {
                    session_id: "ses_1".into(),
                    seq: 2,
                    kind: EventType::DecisionResolved,
                    payload: json!({
                        "decision_id": "dec_old",
                        "title": "Pin persistence",
                        "option_ids": ["synced"],
                        "option_labels": ["Host-synced pins"],
                        "note": "Keep checklist ticks local",
                    }),
                    ts: 200,
                },
            ];
            tr.last_seq = 2;
        });

        // Resolved historical decision renders cleanly and can be pinned.
        assert!(has_key(&mut ui, "decision-resolved-card-1"), "{look:?}: resolved decision card shown");
        assert!(has_key(&mut ui, "decision-card-dec_multi"), "{look:?}: active multi-select decision shown");

        // Select second option in addition to default recommended first option, plus Other.
        click_key(&mut ui, "decision-opt-dec_multi-mermaid");
        click_key(&mut ui, "decision-other-dec_multi");
        assert!(has_key(&mut ui, "decision-other-input-dec_multi"), "{look:?}: custom Other input opens");
        assert!(ui_state(&mut ui, |s| {
            let picks = s.decision_multi_picks.get("dec_multi").cloned().unwrap_or_default();
            picks.iter().any(|x| x == "steps")
                && picks.iter().any(|x| x == "mermaid")
                && s.decision_other_active.contains("dec_multi")
        }), "{look:?}: multi-select + Other state recorded");

        click_key(&mut ui, "decision-confirm-dec_multi");
        assert!(ui_state(&mut ui, |s| s.decisions.is_empty()), "{look:?}: multi-select decision dismissed");
    }
}

#[test]
fn message_and_section_pinning_bar_inspector_rename_and_rewind() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("review", look, (1360.0, 900.0));
        ui.update(|s, _| {
            s.decisions.clear();
            s.approvals.clear();
            s.screen = Screen::Session("ses_1".into());
            let tr = s.transcripts.entry("ses_1".into()).or_default();
            tr.events = vec![
                Event {
                    session_id: "ses_1".into(),
                    seq: 1,
                    kind: EventType::Prompt,
                    payload: json!({ "text": "Give me a migration plan" }),
                    ts: 1_000,
                },
                Event {
                    session_id: "ses_1".into(),
                    seq: 2,
                    kind: EventType::AgentMessage,
                    payload: json!({ "text": "## Migration Steps\n\n1. Back up database\n2. Run schema update\n\n## Rollback\n\nRestore snapshot." }),
                    ts: 2_000,
                },
            ];
            tr.last_seq = 2;
        });

        // No pins yet -> sticky pinned bar is hidden and Pinned tab is not shown.
        assert!(!has_key(&mut ui, "session-pinned-bar"), "{look:?}: no pinned bar when empty");
        assert!(!ui_state(&mut ui, |s| crate::panel::tabs(s).contains(&PanelTab::Pinned)));

        // Pin the whole prompt and pin the first Markdown heading section ("section:0").
        ui.frame(0.016);
        click_key(&mut ui, "pin-prompt-1");
        click_key(&mut ui, "pin-section-0");
        assert!(ui_state(&mut ui, |s| s.active_session_message_pins("ses_1").len() == 2));
        assert!(has_key(&mut ui, "session-pinned-bar"), "{look:?}: sticky pinned bar appears");
        assert!(ui_state(&mut ui, |s| crate::panel::tabs(s).contains(&PanelTab::Pinned)));

        // Open the Pinned inspector via the sticky bar button.
        click_key(&mut ui, "pinned-bar-open-panel");
        assert!(ui_state(&mut ui, |s| s.panel_shown() == Some(PanelTab::Pinned)));
        assert!(has_key(&mut ui, "pinned-panel-list"), "{look:?}: Pinned inspector lists pinned items");

        // Jump from the sticky bar highlights the target message.
        let mut jumped_seq = 0i64;
        ui.update(|s, _| jumped_seq = s.active_session_message_pins("ses_1")[0].event_seq);
        click_key(&mut ui, "pinned-bar-jump");
        assert!(ui_state(&mut ui, move |s| s.is_event_highlighted("ses_1", jumped_seq)));

        // Inline rename the first pin and save.
        let mut pin_id = String::new();
        ui.update(|s, _| pin_id = s.active_session_message_pins("ses_1")[0].pin_id.clone());
        click_key(&mut ui, &format!("pin-rename-{pin_id}"));
        ui.update(|s, _| {
            if let Some((_, ed)) = s.pin_renaming.as_mut() {
                *ed = rune::TextEdit::new("Prod Rollout Steps");
            }
        });
        click_key(&mut ui, &format!("pin-rename-save-{pin_id}"));
        let pin_id_check = pin_id.clone();
        assert!(ui_state(&mut ui, move |s| {
            s.active_session_message_pins("ses_1")
                .iter()
                .any(|p| p.pin_id == pin_id_check && p.title == "Prod Rollout Steps")
        }), "{look:?}: inline pin rename saved");

        // Rewinding past seq 1 automatically hides pins belonging to rewound seq 2.
        ui.update(|s, _| {
            let tr = s.transcripts.get_mut("ses_1").unwrap();
            tr.events.push(Event {
                session_id: "ses_1".into(),
                seq: 3,
                kind: EventType::SessionRewound,
                payload: json!({ "cutoff_seq": 1 }),
                ts: 3_000,
            });
            tr.last_seq = 3;
        });
        assert!(ui_state(&mut ui, |s| {
            let active = s.active_session_message_pins("ses_1");
            active.len() == 1 && active[0].event_seq == 1
        }), "{look:?}: pins on rewound events are filtered out");

        // Unpin remaining pin -> bar disappears.
        let mut last_pin_id = String::new();
        ui.update(|s, _| last_pin_id = s.active_session_message_pins("ses_1")[0].pin_id.clone());
        click_key(&mut ui, &format!("pin-remove-{last_pin_id}"));
        assert!(!has_key(&mut ui, "session-pinned-bar"), "{look:?}: pinned bar disappears after unpin");
    }
}
