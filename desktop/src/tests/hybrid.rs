//! Tests for Unified Hybrid mode (L0 Decisions · L1 Artifact Canvas · L2 Trace),
//! spatial review pins, untrusted agent decisions, and strict `admin = false` gating
//! across both macOS and GNOME looks.

use super::*;
use crate::look::Look;
use crate::model::{HybridAltitude, HybridArtifactTab};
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
fn hybrid_mode_switches_altitudes_and_back_to_classic() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("hybrid", look, (1360.0, 860.0));
        assert!(has_key(&mut ui, "hybrid-root"), "{look:?}: hybrid root shown");
        assert!(has_key(&mut ui, "hybrid-l0-stage"), "{look:?}: starts at L0");
        assert!(has_key(&mut ui, "hybrid-l0-rail"), "{look:?}: ambient rail shown");

        // Switch to L1 Artifact Canvas
        click_key(&mut ui, "alt-l1");
        assert!(has_key(&mut ui, "hybrid-l1-stage"), "{look:?}: L1 canvas shown");
        assert!(has_key(&mut ui, "hybrid-pin-inspector"), "{look:?}: pin inspector shown");
        assert!(has_key(&mut ui, "hybrid-l2-dock"), "{look:?}: collapsed L2 dock shown");

        // Expand into L2 Live Trace via bottom dock
        click_key(&mut ui, "hybrid-l2-dock");
        assert!(has_key(&mut ui, "hybrid-l2-stage"), "{look:?}: L2 trace shown");
        assert!(has_key(&mut ui, "hybrid-l2-header"), "{look:?}: L2 header shown");

        // Exit back to Classic mode
        click_key(&mut ui, "hybrid-exit");
        assert!(!has_key(&mut ui, "hybrid-root"), "{look:?}: returned to classic");
        assert!(has_key(&mut ui, "sidebar-hybrid-toggle"), "{look:?}: sidebar re-entry shown");

        // Re-enter Hybrid mode cleanly via sidebar pill (must not open Settings)
        click_key(&mut ui, "sidebar-hybrid-toggle");
        assert!(has_key(&mut ui, "hybrid-root"), "{look:?}: re-entered hybrid from sidebar");
        assert!(ui_state(&mut ui, |s| s.settings.is_none()), "{look:?}: settings not triggered");
    }
}

#[test]
fn hybrid_decision_stack_enforces_admin_and_desktop_only_boundaries() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("hybrid", look, (1360.0, 860.0));
        ui.update(|s, _| {
            s.admin = false;
            s.approvals = vec![PendingApproval {
                approval_id: "apr_admin_only".into(),
                session_id: "ses_1".into(),
                connector_id: BUILTIN_CONNECTOR_ID.into(),
                connector_name: "AgentOS".into(),
                tool: "create_automation".into(),
                arguments: json!({"desktop_only": true, "check": "gh pr checks"}),
                summary: Some("Create automation with host check".into()),
                requested_at: 1_700_000_000_000,
                expires_at: 1_700_000_600_000,
            }];
            s.hybrid_decision_idx = 0;
        });
        // Non-admin paired desktop MUST NOT get Approve or Always Allow on desktop_only approval.
        assert!(
            has_key(&mut ui, "l0-desktop-only-apr_admin_only"),
            "{look:?}: non-admin must see local-desktop notice"
        );
        assert!(
            !has_key(&mut ui, "l0-approve-apr_admin_only"),
            "{look:?}: non-admin must not see Approve button on desktop_only"
        );
        assert!(
            !has_key(&mut ui, "l0-always-allow-apr_admin_only"),
            "{look:?}: non-admin must never see Always Allow"
        );
        // Deny remains available so paired devices can still reject safely.
        assert!(has_key(&mut ui, "l0-deny-apr_admin_only"), "{look:?}: deny remains available");

        // Local admin sees Approve button.
        ui.update(|s, _| s.admin = true);
        assert!(has_key(&mut ui, "l0-approve-apr_admin_only"), "{look:?}: admin sees Approve");
    }
}

#[test]
fn hybrid_agent_fork_is_separate_from_approvals_and_can_confirm() {
    let mut ui = ui_scene("hybrid", Look::Mac, (1360.0, 860.0));
    ui.update(|s, _| {
        s.approvals.clear();
        s.hybrid_decision_idx = 0;
    });
    assert!(has_key(&mut ui, "l0-agent-fork-dec_demo_1"));
    click_key(&mut ui, "fork-opt-dec_demo_1-fast_0rtt");
    assert!(ui_state(&mut ui, |s| {
        s.hybrid_option_pick.get("dec_demo_1").map(String::as_str) == Some("fast_0rtt")
    }));
    click_key(&mut ui, "l0-confirm-dec_demo_1");
    assert!(ui_state(&mut ui, |s| s.decisions.is_empty()));
}

#[test]
fn hybrid_spatial_pins_add_remove_and_batch_apply() {
    let mut ui = ui_scene("hybrid", Look::Mac, (1360.0, 860.0));
    ui.update(|s, _| {
        s.set_hybrid_altitude(HybridAltitude::L1Canvas);
        s.hybrid_artifact_tab = HybridArtifactTab::Diff;
        s.pin_path = rune::TextEdit::new("crates/proto/src/review.rs");
        s.pin_lines = rune::TextEdit::new("10-14");
        s.pin_note = rune::TextEdit::new("Keep path validation strict");
    });
    click_key(&mut ui, "hybrid-add-pin");
    assert!(ui_state(&mut ui, |s| s.session_review_pins("ses_1").len() == 3));

    click_key(&mut ui, "hybrid-apply-pins");
    assert!(ui_state(&mut ui, |s| {
        s.hybrid_altitude == HybridAltitude::L2Trace
            && s.session_review_pins("ses_1")
                .iter()
                .all(|p| p.status == ReviewPinStatus::Applying)
    }));

    // Live host notification transitions pins to Applied when turn ends.
    ui.update(|s, _| {
        s.on_review_pin_changed(ReviewPinChanged {
            session_id: "ses_1".into(),
            pin_id: "pin_demo_1".into(),
            pin: Some(ReviewPin {
                pin_id: "pin_demo_1".into(),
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
    });
    assert!(ui_state(&mut ui, |s| {
        s.session_review_pins("ses_1")
            .iter()
            .any(|p| p.pin_id == "pin_demo_1" && p.status == ReviewPinStatus::Applied)
    }));
}

#[test]
fn hybrid_l1_loads_and_shows_diff_even_when_classic_panel_is_closed_and_pins_exist() {
    for look in [Look::Mac, Look::Gnome] {
        let mut ui = ui_scene("hybrid", look, (1360.0, 860.0));
        ui.update(|s, _| {
            // Classic right panel is explicitly closed; Hybrid L1 must still sync & show diffs.
            s.panel_open = false;
            if let Some(sess) = s.sessions.iter_mut().find(|x| x.session_id == "ses_1") {
                sess.worktree = Some(SessionWorktree {
                    branch: "fix/sync-deltas".into(),
                    path: "/tmp/ws".into(),
                });
            }
            s.set_hybrid_altitude(HybridAltitude::L1Canvas);
            s.hybrid_artifact_tab = HybridArtifactTab::Diff;
            assert!(
                s.browse.session.as_deref() == Some("ses_1"),
                "files_sync should bind browse session in Hybrid L1 with panel_open = false"
            );
            assert!(
                s.browse.changes == crate::files::Load::Loading,
                "Hybrid L1 Diff should trigger load_changes even with Classic panel closed"
            );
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
        // Demo scene has 2 queued pins on ses_1 — diff view MUST still be rendered!
        assert!(
            ui_state(&mut ui, |s| !s.session_review_pins("ses_1").is_empty()),
            "{look:?}: pins exist on ses_1"
        );
        assert!(
            has_key(&mut ui, "changes-body"),
            "{look:?}: real diff surface must remain visible alongside review pins"
        );
        assert!(
            has_key(&mut ui, "l1-changed-chips"),
            "{look:?}: changed file target chips should appear"
        );
        assert!(
            has_key(&mut ui, "hybrid-new-session"),
            "{look:?}: New Session button should be present in Hybrid rail"
        );
    }
}

