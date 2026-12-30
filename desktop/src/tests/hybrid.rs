//! Tests for integrated agent choices (`agenthost__ask_decision`) in Home & Session
//! and PR-style review comments (`review_pin.*`) inside the Changes & Files panel
//! across both macOS and GNOME looks.

use super::*;
use crate::look::Look;
use crate::model::{PanelTab, Screen};
use agenthost_proto::*;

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
fn agent_decision_surfaces_in_home_needs_and_answers_inline_in_session() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("review", look, (1360.0, 860.0));
        // No separate Hybrid toggle pill in the sidebar.
        assert!(!has_key(&mut ui, "sidebar-hybrid-toggle"), "{look:?}: no separate hybrid toggle");

        // On Home, when no approval supersedes it on ses_1, the pending agent choice appears in "Needs you".
        ui.update(|s, _| {
            s.approvals.clear();
            s.open_home();
        });
        assert!(has_key(&mut ui, "need-decision-dec_demo_1"), "{look:?}: decision listed in Home -> Needs you");

        // Clicking it jumps straight to the session with the inline choice card.
        click_key(&mut ui, "need-decision-dec_demo_1");
        assert!(ui_state(&mut ui, |s| s.screen == Screen::Session("ses_1".into())));
        assert!(has_key(&mut ui, "decision-card-dec_demo_1"), "{look:?}: inline decision card shown in session");

        // Pick option 2 and confirm.
        click_key(&mut ui, "decision-opt-dec_demo_1-fast_0rtt");
        assert!(ui_state(&mut ui, |s| {
            s.decision_option_pick.get("dec_demo_1").map(String::as_str) == Some("fast_0rtt")
        }));
        click_key(&mut ui, "decision-confirm-dec_demo_1");
        assert!(ui_state(&mut ui, |s| s.decisions.is_empty()), "{look:?}: decision cleared after confirm");
        assert!(!has_key(&mut ui, "decision-card-dec_demo_1"), "{look:?}: card dismissed");
    }
}

#[test]
fn review_comments_integrate_into_changes_panel_and_send_batch() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("review", look, (1360.0, 860.0));
        ui.update(|s, _| {
            if let Some(sess) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
                sess.worktree = Some(SessionWorktree {
                    branch: "fix/sync-deltas".into(),
                    path: "/tmp/ws".into(),
                });
            }
            s.show_panel(PanelTab::Changes);
            s.changes_loaded(
                "ses_1",
                Ok(SessionChanges {
                    branch: "fix/sync-deltas".into(),
                    base: "abc123".into(),
                    against: Some("origin/main".into()),
                    patch: "diff --git a/ios/Sync/EventStore.swift b/ios/Sync/EventStore.swift\n--- a/ios/Sync/EventStore.swift\n+++ b/ios/Sync/EventStore.swift\n@@ -41,2 +41,3 @@\n let x = 1\n+let y = 2\n".into(),
                    truncated: false,
                }),
            );
        });

        // Diff is visible alongside the review comments tray and file comment button.
        assert!(has_key(&mut ui, "changes-body"), "{look:?}: diff view rendered");
        assert!(has_key(&mut ui, "changes-comment-0"), "{look:?}: per-file comment button shown");
        assert!(has_key(&mut ui, "review-tray"), "{look:?}: review tray shown for queued comments");

        // Click the file comment button to open the inline comment editor and add a 3rd comment.
        click_key(&mut ui, "changes-comment-0");
        assert!(has_key(&mut ui, "review-comment-editor"), "{look:?}: comment editor opens");
        ui.update(|s, _| {
            s.review_comment_note = rune::TextEdit::new("Add a unit test for out-of-order seqs");
        });
        click_key(&mut ui, "review-comment-add");
        assert!(ui_state(&mut ui, |s| s.session_review_pins("ses_1").len() == 3));

        // Send all queued comments in one pass.
        click_key(&mut ui, "review-send-comments");
        assert!(ui_state(&mut ui, |s| {
            s.session_review_pins("ses_1")
                .iter()
                .all(|p| p.status == ReviewPinStatus::Applying)
        }));

        // Live host notification marks comments Applied.
        ui.update(|s, _| {
            for id in ["pin_demo_1", "pin_demo_2"] {
                s.on_review_pin_changed(ReviewPinChanged {
                    session_id: "ses_1".into(),
                    pin_id: id.into(),
                    pin: Some(ReviewPin {
                        pin_id: id.into(),
                        session_id: "ses_1".into(),
                        path: "ios/Sync/EventStore.swift".into(),
                        start_line: 42,
                        end_line: 44,
                        snippet: None,
                        note: "Done".into(),
                        status: ReviewPinStatus::Applied,
                        applied_seq: Some(9),
                        created_at: 1,
                        updated_at: 2,
                    }),
                    removed: false,
                });
            }
        });
        assert!(ui_state(&mut ui, |s| {
            s.session_review_pins("ses_1")
                .iter()
                .any(|p| p.pin_id == "pin_demo_1" && p.status == ReviewPinStatus::Applied)
        }));
    }
}
