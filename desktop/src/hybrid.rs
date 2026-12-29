//! Unified Hybrid workspace: Semantic Zoom (`L0 Decisions` · `L1 Artifact Canvas` ·
//! `L2 Live Trace`) combining cross-session decision triage, spatial review pins,
//! and on-demand raw ACP trace inspection.
//!
//! Styled strictly with `look::Theme` tokens (`btn_radius`, `row_radius`,
//! `box_radius`, `card_radius`, `t.button`, `t.field`, `agent_badge`) so both
//! macOS and GNOME looks stay native and consistent with Classic mode.
//!
//! Security invariants enforced visually and functionally:
//! - Host approvals (`PendingApproval`) are strictly separated from untrusted agent
//!   choices (`AgentDecision`): distinct amber host-verified surface, explicit
//!   button confirmation (no accidental `Return` confirm), and `admin` gating for
//!   `Always Allow` and `desktop_only` proposals.

use crate::commands::{self, Cmd};
use crate::icons as ic;
use crate::look::{agent_badge, Btn, Theme, MEDIUM, PRESS_SCALE};
use crate::model::{App, Conn, HybridAltitude, HybridArtifactTab, Screen, Status};
use crate::view::clip;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use rune_kit::Kit;

fn mono_small_font(t: &Theme) -> TextStyle {
    TextStyle::new(t.fs_mono_small, 400.0).mono().lh((t.fs_mono_small * 1.45).round())
}

/// One item in the cross-session L0 Decision Stack.
enum DecisionItem<'a> {
    /// Host-verified security boundary (`PendingApproval`).
    HostApproval(&'a PendingApproval),
    /// Untrusted structured choice surfaced by a sandboxed agent (`AgentDecision`).
    AgentFork(&'a AgentDecision),
    /// Idle session with queued spatial review pins ready to review in L1.
    PinReview(&'a Session, usize),
}

fn collect_stack<'a>(s: &'a App) -> Vec<DecisionItem<'a>> {
    let mut items = Vec::new();
    for a in &s.approvals {
        items.push(DecisionItem::HostApproval(a));
    }
    for d in &s.decisions {
        items.push(DecisionItem::AgentFork(d));
    }
    for x in &s.sessions {
        if x.archived_at.is_some() || x.state.is_terminal() {
            continue;
        }
        let queued = s
            .session_review_pins(&x.session_id)
            .iter()
            .filter(|p| p.status == ReviewPinStatus::Queued)
            .count();
        if queued > 0 {
            items.push(DecisionItem::PinReview(x, queued));
        }
    }
    items
}

/// Top-level Hybrid workspace replacing Classic sidebar + main pane when enabled.
pub fn screen(s: &App, t: &Theme, k: &Kit) -> El {
    let stack = collect_stack(s);
    let body = row()
        .key("hybrid-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(ambient_rail(s, t, &stack))
        .child(stage(s, t, k, &stack));

    col()
        .key("hybrid-root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.window)
        .child(altitude_bar(s, t, stack.len()))
        .child(body)
}

// ---------------------------------------------------------------------------
// Top Altitude Bar (L0 Decisions · L1 Canvas · L2 Trace)
// ---------------------------------------------------------------------------

fn altitude_bar(s: &App, t: &Theme, blocking_count: usize) -> El {
    let mac = t.mac();
    let alt = s.hybrid_altitude;
    let sess_name = s.current().map(|x| clip(&s.session_title(x), 28));
    let seg_h = if mac { 24.0 } else { 28.0 };

    let seg = |key: &str, code: &str, label: &str, badge: Option<(String, Color)>, active: bool, active_bg: Color, target: HybridAltitude| {
        let fg = if active { Color::WHITE } else { t.text2 };
        let code_fg = if active {
            Color::WHITE.alpha(0.85)
        } else if target == HybridAltitude::L2Trace {
            t.pr
        } else {
            t.text3
        };
        let mut r = row()
            .key(key.to_string())
            .h(seg_h)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .radius(t.btn_radius)
            .role("tab")
            .label(format!("{code} {label}"))
            .checked(active)
            .focusable(true)
            .press_scale(PRESS_SCALE)
            .on_press(move |s: &mut App, tx: &mut Tx| {
                s.set_hybrid_altitude(target);
                tx.settle();
            })
            .child(text(code).font(TextStyle::new(t.fs_small, MEDIUM)).color(code_fg))
            .child(text(label).font(TextStyle::new(t.fs_small + 0.5, if active { MEDIUM } else { 400.0 })).color(fg));
        if let Some((b_txt, b_col)) = badge {
            let bh = 16.0;
            r = r.child(
                row()
                    .h(bh)
                    .px(5.0)
                    .center()
                    .radius(bh / 2.0)
                    .fill(if active { Color::BLACK.alpha(0.24) } else { b_col.alpha(0.20) })
                    .child(text(b_txt).font(TextStyle::new(10.5, MEDIUM)).color(if active { Color::WHITE } else { b_col })),
            );
        }
        if active {
            r.fill(active_bg)
        } else {
            r.hover(Color::WHITE.alpha(0.06))
        }
    };

    let switcher = row()
        .key("hybrid-altitude-switcher")
        .gap(2.0)
        .padding(2.0)
        .radius(t.btn_radius + 2.0)
        .fill(Color::WHITE.alpha(0.06))
        .border(0.5, t.sep)
        .role("tablist")
        .label("Workspace Altitude")
        .child(seg(
            "alt-l0",
            "L0",
            "Decisions",
            (blocking_count > 0).then(|| (blocking_count.to_string(), if !s.approvals.is_empty() { t.warn } else { t.accent })),
            alt == HybridAltitude::L0Decisions,
            t.accent,
            HybridAltitude::L0Decisions,
        ))
        .child(seg(
            "alt-l1",
            "L1",
            "Canvas",
            None,
            alt == HybridAltitude::L1Canvas,
            t.accent,
            HybridAltitude::L1Canvas,
        ))
        .child(seg(
            "alt-l2",
            "L2",
            "Trace",
            None,
            alt == HybridAltitude::L2Trace,
            t.pr,
            HybridAltitude::L2Trace,
        ));

    let mut left = row()
        .gap(8.0)
        .center_y()
        .min_w(0.0)
        .child(text("AgentOS").font(TextStyle::new(t.fs, MEDIUM)).color(t.text));
    if let Some(name) = sess_name {
        left = left
            .child(text("/").font(t.font_small()).color(t.text3))
            .child(text(name).font(t.font_small()).color(t.text2).truncate());
    }

    let classic_btn = t
        .button_tx("Classic", Btn::Default, None, |s: &mut App, tx: &mut Tx| {
            s.set_hybrid_mode(false);
            tx.settle();
        })
        .key("hybrid-exit")
        .label("Classic View");

    let conn_status = match &s.conn {
        Conn::Connected => t.status(t.ok, if s.admin { "Local Admin" } else { "Paired Device" }, false),
        _ => t.status(t.warn, "Offline", true),
    };

    let mut bar = row()
        .key("hybrid-toolbar")
        .w_full()
        .h(t.toolbar_h)
        .pl(if mac { 84.0 } else { 14.0 })
        .pr(14.0)
        .gap(12.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
        .window_drag()
        .child(left)
        .child(el().grow(1.0))
        .child(switcher)
        .child(el().grow(1.0))
        .child(conn_status)
        .child(classic_btn);

    if !mac {
        bar = bar.children(crate::view::window_buttons(t));
    }
    bar
}

// ---------------------------------------------------------------------------
// Persistent Left L0 Session Rail
// ---------------------------------------------------------------------------

fn ambient_rail(s: &App, t: &Theme, stack: &[DecisionItem<'_>]) -> El {
    let mac = t.mac();
    let ordered_ids = s.sidebar_order();
    let mut live_sessions: Vec<&Session> = ordered_ids
        .iter()
        .filter_map(|id| s.session(id))
        .filter(|x| x.archived_at.is_none())
        .collect();
    if live_sessions.is_empty() {
        live_sessions = s.sessions.iter().filter(|x| x.archived_at.is_none()).collect();
    }

    let new_btn = t
        .icon_button_cmd(&ic::PLUS, if mac { 13.0 } else { 15.0 }, "New Session", Cmd::NewSession, |s, tx| {
            commands::run(s, Cmd::NewSession, tx);
        })
        .key("hybrid-new-session");

    let mut header = row()
        .w_full()
        .px(12.0)
        .pt(10.0)
        .pb(6.0)
        .gap(6.0)
        .center_y()
        .child(text("SESSIONS").font(TextStyle::new(11.0, MEDIUM)).color(t.text3).grow(1.0));
    if !stack.is_empty() {
        let bh = 18.0;
        let col_c = if !s.approvals.is_empty() { t.warn } else { t.accent_text };
        header = header.child(
            row()
                .h(bh)
                .px(7.0)
                .center()
                .radius(bh / 2.0)
                .fill(col_c.alpha(0.14))
                .child(text(format!("{} blocking", stack.len())).font(TextStyle::new(10.5, MEDIUM)).color(col_c)),
        );
    }
    header = header.child(new_btn);

    let mut tiles = col().key("hybrid-l0-rail-list").w_full().gap(if mac { 2.0 } else { 3.0 }).px(8.0).pb(10.0);
    if live_sessions.is_empty() {
        tiles = tiles.child(
            col()
                .padding(12.0)
                .radius(t.box_radius)
                .fill(t.boxed)
                .border(0.5, t.sep)
                .gap(4.0)
                .child(text("No active sessions").font(t.font()).color(t.text2))
                .child(text("Click + above to start an agent.").font(t.font_small()).color(t.text3)),
        );
    } else {
        for x in live_sessions {
            tiles = tiles.child(ambient_tile(s, t, x));
        }
    }

    let mut rail = col()
        .key("hybrid-l0-rail")
        .w(268.0)
        .min_w(268.0)
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar_bottom)
        .gradient(t.sidebar_top, t.sidebar_bottom)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.pane_edge)
        .child(header)
        .child(tiles.grow(1.0).min_h(0.0).scroll(ScrollSpec::default()));

    // Non-blocking incoming approval card when focused in L1/L2.
    if s.hybrid_altitude != HybridAltitude::L0Decisions {
        if let Some(a) = s.approvals.first() {
            rail = rail.child(incoming_approval_card(s, t, a));
        }
    }

    let footer = row()
        .w_full()
        .px(12.0)
        .py(9.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], t.sep)
        .center_y()
        .child(t.small("Sandbox").grow(1.0))
        .child(t.status(t.ok, "OS isolated", false));

    rail.child(footer)
}

fn ambient_tile(s: &App, t: &Theme, x: &Session) -> El {
    let selected = matches!(&s.screen, Screen::Session(id) if id == &x.session_id);
    let status = Status::of(x.state);
    let has_approval = s.approvals.iter().any(|a| a.session_id == x.session_id);
    let has_fork = s.decisions.iter().any(|d| d.session_id == x.session_id);
    let pins = s.session_review_pins(&x.session_id);
    let queued = pins.iter().filter(|p| p.status == ReviewPinStatus::Queued).count();
    let applying = pins.iter().filter(|p| p.status == ReviewPinStatus::Applying).count();

    let (dot_col, badge_txt, sub_txt) = if has_approval {
        (t.warn, Some(("Approve".to_string(), t.warn)), "Waiting host approval".to_string())
    } else if has_fork {
        (t.accent, Some(("Choice".to_string(), t.accent_text)), "Waiting for your choice".to_string())
    } else if applying > 0 {
        (t.pr, Some((format!("Applying {applying}"), t.pr)), "Applying spatial pins…".to_string())
    } else if queued > 0 {
        (t.accent, Some((format!("{queued} pin{}", if queued == 1 { "" } else { "s" }), t.accent_text)), "Queued for review".to_string())
    } else if status == Status::Working {
        (t.ok, None, format!("{} · Running", x.agent.display_name()))
    } else if status == Status::Failed {
        (t.danger, Some(("Failed".to_string(), t.danger)), x.state_reason.clone().unwrap_or_else(|| "Session failed".into()))
    } else {
        (t.text3, None, format!("{} · Idle", x.agent.display_name()))
    };

    let mut top_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(clip(&s.session_title(x), 24))
                .font(TextStyle::new(t.fs - 0.5, if selected { MEDIUM } else { 400.0 }))
                .color(if selected { Color::WHITE } else { t.text })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );

    if let Some((b, c)) = badge_txt {
        let bh = 16.0;
        top_row = top_row.child(
            row()
                .h(bh)
                .px(6.0)
                .center()
                .radius(bh / 2.0)
                .fill(c.alpha(0.16))
                .child(text(b).font(TextStyle::new(10.0, MEDIUM)).color(c)),
        );
    }

    let sid = x.session_id.clone();
    let mut tile = row()
        .key(format!("l0-tile-{}", x.session_id))
        .w_full()
        .px(8.0)
        .py(7.0)
        .gap(9.0)
        .center_y()
        .radius(t.row_radius)
        .role("button")
        .label(format!("Open {}", s.session_title(x)))
        .focusable(true)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.open_session(&sid);
            // If you're already in L2 Trace, stay in L2; otherwise open L1 Canvas.
            if s.hybrid_altitude == HybridAltitude::L0Decisions {
                s.set_hybrid_altitude(HybridAltitude::L1Canvas);
            } else {
                s.files_sync();
            }
            tx.settle();
        })
        .child(agent_badge(t, x.agent, 22.0, status != Status::Ended))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(top_row)
                .child(
                    row()
                        .gap(5.0)
                        .center_y()
                        .child(t.dot(dot_col, 6.0))
                        .child(text(sub_txt).font(t.font_small()).color(t.text2).truncate()),
                ),
        );

    if selected {
        tile = tile.fill(t.row_selected);
    } else {
        tile = tile.hover(t.row_hover);
    }
    tile
}

fn incoming_approval_card(s: &App, t: &Theme, a: &PendingApproval) -> El {
    let desktop_only = a.arguments.get("desktop_only").and_then(|v| v.as_bool()).unwrap_or(false);
    let can_approve = !desktop_only || s.admin;
    let id_ok = a.approval_id.clone();
    let summary = a.summary.as_deref().unwrap_or(&a.tool);
    let mut actions = row().w_full().gap(6.0).center_y();
    if can_approve {
        actions = actions.child(
            t.button("Allow Once", Btn::Primary, None, move |s: &mut App| s.respond(&id_ok, true))
                .key(format!("rail-approve-{}", a.approval_id))
                .grow(1.0),
        );
    } else {
        actions = actions.child(
            text("Approve on local desktop")
                .font(TextStyle::new(t.fs_small, MEDIUM))
                .color(t.warn)
                .grow(1.0)
                .min_w(0.0),
        );
    }
    actions = actions.child(
        t.button("L0", Btn::Default, None, |s: &mut App| s.set_hybrid_altitude(HybridAltitude::L0Decisions))
            .key("rail-jump-l0")
            .label("Open L0"),
    );

    col()
        .key("hybrid-incoming-approval")
        .mx(8.0)
        .mb(8.0)
        .padding(10.0)
        .gap(8.0)
        .radius(t.card_radius)
        .fill(t.warn_tint)
        .border(0.5, t.warn_border)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&ic::WARN, 13.0).color(t.warn))
                .child(text("Host Approval").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.warn)),
        )
        .child(text(clip(summary, 68)).font(t.font_small()).color(t.text).wrap())
        .child(actions)
}

// ---------------------------------------------------------------------------
// Main Stage Router (L0 / L1 / L2)
// ---------------------------------------------------------------------------

fn stage(s: &App, t: &Theme, k: &Kit, stack: &[DecisionItem<'_>]) -> El {
    match s.hybrid_altitude {
        HybridAltitude::L0Decisions => l0_decision_stack(s, t, k, stack),
        HybridAltitude::L1Canvas => l1_artifact_canvas(s, t, k),
        HybridAltitude::L2Trace => l2_live_trace(s, t, k),
    }
}

// ---------------------------------------------------------------------------
// State 1: L0 Cross-Session Decision Stack
// ---------------------------------------------------------------------------

fn l0_decision_stack(s: &App, t: &Theme, k: &Kit, stack: &[DecisionItem<'_>]) -> El {
    let mut main = col()
        .key("hybrid-l0-stage")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(t.content);

    if stack.is_empty() {
        let mut actions = row().gap(8.0).pt(4.0);
        if !s.sessions.is_empty() {
            actions = actions
                .child(
                    t.button_tx("Open L1 Canvas", Btn::Primary, None, |s: &mut App, tx: &mut Tx| {
                        s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                        tx.settle();
                    })
                    .key("l0-empty-open-l1"),
                )
                .child(
                    t.button_tx("Open L2 Trace", Btn::Default, None, |s: &mut App, tx: &mut Tx| {
                        s.set_hybrid_altitude(HybridAltitude::L2Trace);
                        tx.settle();
                    })
                    .key("l0-empty-open-l2"),
                );
        } else {
            actions = actions.child(
                t.button_tx("New Session", Btn::Primary, None, |s: &mut App, tx: &mut Tx| {
                    commands::run(s, Cmd::NewSession, tx);
                })
                .key("l0-empty-open-l1"),
            );
        }
        return main.child(
            col()
                .grow(1.0)
                .w_full()
                .center()
                .gap(8.0)
                .child(icon(&ic::CHECK, 24.0).color(t.ok))
                .child(text("Decision Stack Clear").font(TextStyle::new(17.0, MEDIUM)).color(t.text))
                .child(
                    text("No host approvals, agent choices, or queued review pins are blocking your agents.")
                        .font(t.font())
                        .color(t.text2),
                )
                .child(actions),
        );
    }

    let sel = s.hybrid_decision_idx.min(stack.len() - 1);

    let mut strip = row()
        .key("l0-queue-strip")
        .w_full()
        .px(20.0)
        .py(10.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], t.sep);
    for (idx, item) in stack.iter().enumerate() {
        let (dot_col, label) = match item {
            DecisionItem::HostApproval(a) => (t.warn, clip(&a.tool, 22)),
            DecisionItem::AgentFork(d) => (t.accent, clip(&d.title, 24)),
            DecisionItem::PinReview(x, n) => (t.ok, format!("{} ({n} pin{})", clip(&s.session_title(x), 18), if *n == 1 { "" } else { "s" })),
        };
        let active = idx == sel;
        let pill = row()
            .key(format!("l0-pill-{idx}"))
            .h(t.btn_h)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .radius(t.btn_radius)
            .fill(if active { t.row_selected } else { t.boxed })
            .border(0.5, if active { dot_col.alpha(0.6) } else { t.sep })
            .role("button")
            .label(format!("Decision {}: {}", idx + 1, label))
            .focusable(true)
            .hover(t.row_hover)
            .on_press(move |s: &mut App| s.hybrid_decision_idx = idx)
            .child(t.dot(dot_col, 7.0))
            .child(
                text(label)
                    .font(TextStyle::new(t.fs_small, if active { MEDIUM } else { 400.0 }))
                    .color(if active { t.text } else { t.text2 }),
            );
        strip = strip.child(pill);
    }
    main = main.child(strip);

    let detail = match &stack[sel] {
        DecisionItem::HostApproval(a) => l0_host_approval_card(s, t, a, sel + 1, stack.len()),
        DecisionItem::AgentFork(d) => l0_agent_fork_card(s, t, k, d, sel + 1, stack.len()),
        DecisionItem::PinReview(x, count) => l0_pin_review_card(s, t, x, *count, sel + 1, stack.len()),
    };

    let scroll = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(row().w_full().px(24.0).pt(20.0).pb(28.0).justify_center().child(detail.w_full().max_w(t.column)));

    main.child(scroll)
}

fn kind_badge(label: &str, col_c: Color) -> El {
    let h = 20.0;
    row()
        .h(h)
        .px(8.0)
        .center()
        .radius(h / 2.0)
        .fill(col_c.alpha(0.15))
        .border(0.5, col_c.alpha(0.35))
        .child(text(label).font(TextStyle::new(10.5, MEDIUM)).color(col_c))
}

/// Host-verified security boundary card (amber, strict `admin` enforcement,
/// explicit button confirmation only — never compound side-effect toggles).
fn l0_host_approval_card(s: &App, t: &Theme, a: &PendingApproval, pos: usize, total: usize) -> El {
    let desktop_only = a.arguments.get("desktop_only").and_then(|v| v.as_bool()).unwrap_or(false);
    let can_approve = !desktop_only || s.admin;
    let can_always = s.admin && s.can_stop_asking(a);
    let summary = a.summary.as_deref().unwrap_or(&a.tool);
    let args_pretty = serde_json::to_string_pretty(&a.arguments).unwrap_or_else(|_| a.arguments.to_string());
    let sid = a.session_id.clone();

    let header = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(kind_badge("Host Approval · Verified", t.warn))
                        .child(t.small(format!("{pos} of {total} · {} · {}", a.connector_name, a.tool))),
                )
                .child(text(summary).font(TextStyle::new(17.0, MEDIUM)).color(t.text).wrap()),
        )
        .child(
            t.button_tx("Inspect in L1", Btn::Default, None, move |s: &mut App, tx: &mut Tx| {
                s.open_session(&sid);
                s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                tx.settle();
            })
            .key("l0-approval-inspect-l1"),
        );

    let boundary = row()
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .center_y()
        .radius(t.box_radius)
        .fill(t.warn_tint)
        .border(0.5, t.warn_border)
        .child(icon(&ic::WARN, 15.0).color(t.warn))
        .child(
            text(if desktop_only && !s.admin {
                "This request widens host policy and must be approved from the local desktop."
            } else {
                "Host-enforced security boundary. Explicit confirmation required — never auto-confirmed by Return."
            })
            .font(t.font_small())
            .color(t.text)
            .wrap()
            .grow(1.0)
            .min_w(0.0),
        );

    let payload_box = col()
        .w_full()
        .padding(12.0)
        .gap(6.0)
        .radius(t.box_radius)
        .fill(t.code_bg)
        .border(0.5, t.card_border)
        .child(text("EXACT HOST PARAMETERS").font(TextStyle::new(10.5, MEDIUM)).color(t.text3))
        .child(text(clip(&args_pretty, 1400)).font(mono_small_font(t)).color(t.text).wrap());

    let id_deny = a.approval_id.clone();
    let id_ok = a.approval_id.clone();
    let mut actions = row().w_full().gap(8.0).center_y().pt(4.0);
    actions = actions.child(
        t.button("Deny", Btn::Destructive, None, move |s: &mut App| s.respond(&id_deny, false))
            .key(format!("l0-deny-{}", a.approval_id)),
    );
    actions = actions.child(el().grow(1.0));
    if can_always {
        let aid = a.approval_id.clone();
        actions = actions.child(
            t.button("Approve & Always Allow", Btn::Default, None, move |s: &mut App| {
                s.approve_and_stop_asking(&aid);
            })
            .key(format!("l0-always-allow-{}", a.approval_id)),
        );
    }
    if can_approve {
        actions = actions.child(
            t.button("Approve Exact Action", Btn::Primary, None, move |s: &mut App| s.respond(&id_ok, true))
                .key(format!("l0-approve-{}", a.approval_id)),
        );
    } else {
        actions = actions.child(
            row()
                .key(format!("l0-desktop-only-{}", a.approval_id))
                .h(t.btn_h)
                .px(12.0)
                .center_y()
                .radius(t.btn_radius)
                .fill(t.warn_tint)
                .border(0.5, t.warn_border)
                .child(text("Approve on local desktop").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.warn)),
        );
    }

    col()
        .key(format!("l0-host-approval-{}", a.approval_id))
        .w_full()
        .padding(20.0)
        .gap(14.0)
        .radius(t.card_radius)
        .fill(t.boxed)
        .border(0.5, t.warn_border)
        .child(header)
        .child(boundary)
        .child(payload_box)
        .child(actions)
}

/// Untrusted structured choice card from `agenthost__ask_decision` (blue accent,
/// zero host privileges — pure prompt-reply steering).
fn l0_agent_fork_card(s: &App, t: &Theme, _k: &Kit, d: &AgentDecision, pos: usize, total: usize) -> El {
    let chosen_id = s
        .hybrid_option_pick
        .get(&d.decision_id)
        .cloned()
        .or_else(|| d.options.iter().find(|o| o.recommended).map(|o| o.id.clone()))
        .or_else(|| d.options.first().map(|o| o.id.clone()));

    let sid = d.session_id.clone();
    let header = row()
        .w_full()
        .center_y()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(kind_badge("Agent Choice", t.accent_text))
                        .child(t.small(format!("{pos} of {total} · Pure prompt reply (no host privilege)"))),
                )
                .child(text(&d.title).font(TextStyle::new(17.0, MEDIUM)).color(t.text).wrap()),
        )
        .child(
            t.button_tx("Open in L1", Btn::Default, None, move |s: &mut App, tx: &mut Tx| {
                s.open_session(&sid);
                s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                tx.settle();
            })
            .key("l0-fork-zoom-l1"),
        );

    let summary = col()
        .w_full()
        .padding(12.0)
        .radius(t.box_radius)
        .fill(t.card)
        .border(0.5, t.sep)
        .child(text(&d.summary).font(t.font()).color(t.text2).wrap());

    let mut opts_row = row().w_full().gap(10.0);
    for (i, opt) in d.options.iter().enumerate() {
        let is_selected = chosen_id.as_deref() == Some(opt.id.as_str());
        let did = d.decision_id.clone();
        let oid = opt.id.clone();
        let mut card = col()
            .key(format!("fork-opt-{}-{}", d.decision_id, opt.id))
            .grow(1.0)
            .min_w(0.0)
            .padding(14.0)
            .gap(8.0)
            .radius(t.box_radius)
            .fill(if is_selected { t.accent.alpha(0.10) } else { t.card })
            .border(if is_selected { 1.5 } else { 0.5 }, if is_selected { t.accent } else { t.card_border })
            .role("button")
            .label(format!("Option {}: {}", i + 1, opt.label))
            .focusable(true)
            .hover(t.row_hover)
            .on_press(move |s: &mut App| {
                s.hybrid_option_pick.insert(did.clone(), oid.clone());
            });

        let mut title_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(t.radio(is_selected, true))
            .child(text(&opt.label).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).grow(1.0).min_w(0.0).wrap());
        if opt.recommended {
            let bh = 18.0;
            title_row = title_row.child(
                row()
                    .h(bh)
                    .px(7.0)
                    .center()
                    .radius(bh / 2.0)
                    .fill(t.ok.alpha(0.14))
                    .child(text("Recommended").font(TextStyle::new(10.5, MEDIUM)).color(t.ok)),
            );
        }
        card = card.child(title_row);
        if !opt.summary.is_empty() {
            card = card.child(text(&opt.summary).font(t.font_small()).color(t.text2).wrap());
        }
        if !opt.impact.is_empty() {
            let mut chips = row().w_full().gap(6.0);
            for tag in opt.impact.iter().take(3) {
                chips = chips.child(
                    row()
                        .px(7.0)
                        .py(2.0)
                        .radius(t.btn_radius)
                        .fill(t.control)
                        .child(text(tag).font(TextStyle::new(10.5, 400.0)).color(t.text2)),
                );
            }
            card = card.child(chips);
        }
        if !opt.files.is_empty() {
            let mut fbox = col().w_full().padding(8.0).gap(3.0).radius(t.btn_radius).fill(t.code_bg);
            for f in opt.files.iter().take(4) {
                fbox = fbox.child(text(f).font(mono_small_font(t)).color(t.text2).truncate());
            }
            card = card.child(fbox);
        }
        opts_row = opts_row.child(card);
    }

    let note_field = t
        .field(&s.hybrid_decision_note, "Optional steering note…", |s: &mut App| &mut s.hybrid_decision_note)
        .key("hybrid-decision-note")
        .grow(1.0)
        .min_w(0.0);

    let did_defer = d.decision_id.clone();
    let did_confirm = d.decision_id.clone();
    let confirm_opt = chosen_id.clone();

    let footer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .pt(4.0)
        .child(
            t.button("Defer", Btn::Default, None, move |s: &mut App| s.answer_decision(&did_defer, None, true))
                .key(format!("l0-defer-{}", d.decision_id)),
        )
        .child(note_field)
        .child(
            t.button("Confirm Choice", Btn::Primary, None, move |s: &mut App| {
                s.answer_decision(&did_confirm, confirm_opt.clone(), false);
            })
            .key(format!("l0-confirm-{}", d.decision_id)),
        );

    col()
        .key(format!("l0-agent-fork-{}", d.decision_id))
        .w_full()
        .padding(20.0)
        .gap(14.0)
        .radius(t.card_radius)
        .fill(t.boxed)
        .border(0.5, t.card_border)
        .child(header)
        .child(summary)
        .child(opts_row)
        .child(footer)
}

fn l0_pin_review_card(s: &App, t: &Theme, x: &Session, count: usize, pos: usize, total: usize) -> El {
    let sid = x.session_id.clone();
    let sid_apply = x.session_id.clone();
    let pins: Vec<&ReviewPin> = s
        .session_review_pins(&x.session_id)
        .iter()
        .filter(|p| p.status == ReviewPinStatus::Queued)
        .collect();

    let mut list = col().w_full().gap(6.0);
    for (i, p) in pins.iter().enumerate() {
        let loc = if p.start_line == 0 {
            p.path.clone()
        } else if p.end_line <= p.start_line {
            format!("{}:{}", p.path, p.start_line)
        } else {
            format!("{}:{}-{}", p.path, p.start_line, p.end_line)
        };
        list = list.child(
            col()
                .w_full()
                .padding(10.0)
                .gap(4.0)
                .radius(t.box_radius)
                .fill(t.card)
                .border(0.5, t.sep)
                .child(text(format!("Pin {} · {loc}", i + 1)).font(mono_small_font(t)).color(t.accent_text))
                .child(text(&p.note).font(t.font()).color(t.text).wrap()),
        );
    }

    col()
        .key(format!("l0-pin-review-{}", x.session_id))
        .w_full()
        .padding(20.0)
        .gap(14.0)
        .radius(t.card_radius)
        .fill(t.boxed)
        .border(0.5, t.card_border)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(12.0)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(6.0)
                        .child(
                            row()
                                .gap(8.0)
                                .center_y()
                                .child(kind_badge("Spatial Review", t.ok))
                                .child(t.small(format!("{pos} of {total}"))),
                        )
                        .child(
                            text(format!("{} — {count} queued pin{}", s.session_title(x), if count == 1 { "" } else { "s" }))
                                .font(TextStyle::new(17.0, MEDIUM))
                                .color(t.text),
                        ),
                )
                .child(
                    t.button_tx("Open in L1", Btn::Default, None, move |s: &mut App, tx: &mut Tx| {
                        s.open_session(&sid);
                        s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                        tx.settle();
                    })
                    .key("l0-pin-open-l1"),
                ),
        )
        .child(list)
        .child(
            row()
                .w_full()
                .justify_end()
                .child(
                    t.button(&format!("Apply {count} Pin{}", if count == 1 { "" } else { "s" }), Btn::Primary, None, move |s: &mut App| {
                        s.apply_review_pins(&sid_apply);
                    })
                    .key("l0-pin-apply-now"),
                ),
        )
}

// ---------------------------------------------------------------------------
// State 2: L1 Artifact-First Canvas + Spatial Review Pins
// ---------------------------------------------------------------------------

fn l1_artifact_canvas(s: &App, t: &Theme, k: &Kit) -> El {
    let Some(sess) = s.current().cloned() else {
        return col()
            .key("hybrid-l1-empty")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .center()
            .gap(8.0)
            .child(text("Select a session from the left rail to inspect its files and diffs.").font(t.font()).color(t.text2));
    };

    let sid = sess.session_id.clone();
    let tool_calls = s
        .transcripts
        .get(&sid)
        .map(|tr| tr.events.iter().filter(|e| e.kind == EventType::ToolCall).count())
        .unwrap_or(0);

    let mut meta_bits = vec![sess.agent.display_name().to_string()];
    if !s.browse.branch.is_empty() && s.browse.session.as_deref() == Some(sid.as_str()) {
        meta_bits.push(s.browse.branch.clone());
    }
    let meta = meta_bits.join(" · ");

    let top_bar = row()
        .key("hybrid-l1-milestones")
        .w_full()
        .h(42.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
        .child(agent_badge(t, sess.agent, 20.0, true))
        .child(text(clip(&s.session_title(&sess), 40)).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).truncate())
        .child(t.small(meta).truncate())
        .child(el().grow(1.0))
        .child(artifact_subtabs(s, t));

    let artifact_surface = match s.hybrid_artifact_tab {
        HybridArtifactTab::Diff => l1_diff_surface(s, t, k, &sid),
        HybridArtifactTab::Files => l1_files_surface(s, t, k),
        HybridArtifactTab::Plan => l1_plan_surface(s, t, &sid),
    };

    let center_and_pins = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .child(artifact_surface.grow(1.0).min_h(0.0))
                .child(pin_composer_bar(s, t, &sid)),
        )
        .child(pin_batch_inspector(s, t, &sid));

    let l2_dock = row()
        .key("hybrid-l2-dock")
        .w_full()
        .h(34.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([0.5, 0.0, 0.0, 0.0], t.sep)
        .role("button")
        .label("Expand L2 Raw Trace")
        .focusable(true)
        .hover(t.row_hover)
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.set_hybrid_altitude(HybridAltitude::L2Trace);
            tx.settle();
        })
        .child(kind_badge("L2 Trace", t.pr))
        .child(t.small(format!("{tool_calls} tool calls · chat, tool log & rewind")).grow(1.0))
        .child(text("Open Chat & Trace ▲").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.pr));

    col()
        .key("hybrid-l1-stage")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(t.content)
        .child(top_bar)
        .child(center_and_pins)
        .child(l2_dock)
}

fn artifact_subtabs(s: &App, t: &Theme) -> El {
    let tab = |key: &str, label: &str, which: HybridArtifactTab| {
        let active = s.hybrid_artifact_tab == which;
        row()
            .key(key.to_string())
            .h(if t.mac() { 22.0 } else { 26.0 })
            .px(10.0)
            .center_y()
            .radius(t.btn_radius)
            .fill(if active { Color::WHITE.alpha(0.12) } else { Color::TRANSPARENT })
            .hover(Color::WHITE.alpha(0.06))
            .role("tab")
            .label(label.to_string())
            .checked(active)
            .focusable(true)
            .on_press(move |s: &mut App| {
                s.hybrid_artifact_tab = which;
                s.files_sync();
            })
            .child(
                text(label)
                    .font(TextStyle::new(t.fs_small, if active { MEDIUM } else { 400.0 }))
                    .color(if active { t.text } else { t.text2 }),
            )
    };
    row()
        .gap(2.0)
        .padding(2.0)
        .radius(t.btn_radius + 2.0)
        .fill(Color::WHITE.alpha(0.06))
        .border(0.5, t.sep)
        .role("tablist")
        .label("Artifact View")
        .child(tab("l1-tab-diff", "Diff", HybridArtifactTab::Diff))
        .child(tab("l1-tab-files", "Files", HybridArtifactTab::Files))
        .child(tab("l1-tab-plan", "Checkpoints", HybridArtifactTab::Plan))
}

fn l1_diff_surface(s: &App, t: &Theme, k: &Kit, sid: &str) -> El {
    if !s.changes_available() {
        return col()
            .key("l1-no-worktree")
            .w_full()
            .h_full()
            .center()
            .padding(24.0)
            .gap(8.0)
            .child(text("No branch diff for this session").font(TextStyle::new(t.fs + 1.0, MEDIUM)).color(t.text))
            .child(
                text("This session edits the workspace directly without a separate git branch. Browse Files to inspect code and attach pins.")
                    .font(t.font_small())
                    .color(t.text2)
                    .wrap(),
            )
            .child(
                row()
                    .gap(8.0)
                    .pt(4.0)
                    .child(t.button("Browse Files", Btn::Primary, None, |s: &mut App| {
                        s.hybrid_artifact_tab = HybridArtifactTab::Files;
                        s.files_sync();
                    }))
                    .child(t.button_tx("Open L2 Chat", Btn::Default, None, |s: &mut App, tx: &mut Tx| {
                        s.set_hybrid_altitude(HybridAltitude::L2Trace);
                        tx.settle();
                    })),
            );
    }

    let mut paths: Vec<(String, crate::files::Change)> = s
        .browse
        .counts
        .iter()
        .map(|(p, c)| (p.clone(), *c))
        .collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = col().w_full().h_full().min_h(0.0);

    // Quick-target chips for changed files: clicking targets the pin bar and jumps to that file in the diff.
    if !paths.is_empty() {
        let mut file_chips = row()
            .key("l1-changed-chips")
            .w_full()
            .px(12.0)
            .py(7.0)
            .gap(6.0)
            .center_y()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep);
        file_chips = file_chips.child(t.faint("Pin target:"));
        for (path, ch) in paths.iter().take(6) {
            let p_clone = path.clone();
            let short = path.rsplit('/').next().unwrap_or(path);
            let active = s.pin_path.text == *path;
            let pin_count = s
                .session_review_pins(sid)
                .iter()
                .filter(|p| p.path == *path && p.status == ReviewPinStatus::Queued)
                .count();
            let mut chip = row()
                .key(format!("l1-file-chip-{path}"))
                .h(if t.mac() { 22.0 } else { 26.0 })
                .px(8.0)
                .gap(5.0)
                .center_y()
                .radius(t.btn_radius)
                .fill(if active { t.accent.alpha(0.18) } else { t.boxed })
                .border(0.5, if active { t.accent } else { t.sep })
                .hover(t.row_hover)
                .role("button")
                .label(format!("Target pin at {path}"))
                .focusable(true)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.pin_path = rune::TextEdit::new(&p_clone);
                    if let Some(i) = s.browse.diff.file_index(&p_clone) {
                        s.browse.diff.set_collapsed(i, false);
                        s.browse.diff.scroll_to_file(i, tx);
                    }
                })
                .child(text(short).font(mono_small_font(t)).color(t.text))
                .child(text(format!("+{} −{}", ch.added, ch.removed)).font(TextStyle::new(10.5, 400.0)).color(t.text2));
            if pin_count > 0 {
                let bh = 15.0;
                chip = chip.child(
                    row()
                        .h(bh)
                        .px(4.5)
                        .center()
                        .radius(bh / 2.0)
                        .fill(t.accent)
                        .child(text(pin_count.to_string()).font(TextStyle::new(9.5, MEDIUM)).color(Color::WHITE)),
                );
            }
            file_chips = file_chips.child(chip);
        }
        out = out.child(file_chips);
    }

    // Always render the real diff surface — never replace it when pins exist.
    out.child(crate::files::changes(s, t, k).grow(1.0).min_h(0.0))
}

fn l1_files_surface(s: &App, t: &Theme, k: &Kit) -> El {
    let mut out = col().w_full().h_full().min_h(0.0);
    if let Some(open) = &s.browse.open {
        let p = open.path.clone();
        let targeted = s.pin_path.text == p;
        out = out.child(
            row()
                .w_full()
                .px(12.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .fill(t.boxed)
                .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                .child(t.small(if targeted {
                    format!("Pin composer targets {p}")
                } else {
                    format!("Viewing {p}")
                }).grow(1.0).min_w(0.0).truncate())
                .child(t.small_button(if targeted { "Targeted ✓" } else { "Pin This File" }, move |s: &mut App| {
                    s.pin_path = rune::TextEdit::new(&p);
                })),
        );
    }
    out.child(crate::files::files(s, t, k).grow(1.0).min_h(0.0))
}

fn l1_plan_surface(s: &App, t: &Theme, sid: &str) -> El {
    let mut col_el = col().w_full().padding(18.0).gap(8.0);
    col_el = col_el.child(text("CHECKPOINTS").font(TextStyle::new(11.0, MEDIUM)).color(t.text3));
    if let Some(tr) = s.transcripts.get(sid) {
        let mut shown = 0usize;
        for e in active_events(&tr.events).into_iter().rev() {
            let line = match e.kind {
                EventType::TurnEnd => Some(("✓", t.ok, "Turn completed".to_string())),
                EventType::PinBatchApplied => {
                    let n = e.payload["count"].as_u64().unwrap_or(0);
                    Some(("✓", t.accent_text, format!("Applied {n} spatial review pin{}", if n == 1 { "" } else { "s" })))
                }
                EventType::DecisionResolved => {
                    let lbl = e.payload["option_label"].as_str().or(e.payload["option_id"].as_str()).unwrap_or("Choice resolved");
                    Some(("✓", t.accent_text, format!("Decision: {lbl}")))
                }
                EventType::ApprovalResolved => Some(("✓", t.warn, "Host approval resolved".to_string())),
                _ => None,
            };
            if let Some((mark, col_c, txt)) = line {
                col_el = col_el.child(
                    row()
                        .w_full()
                        .px(12.0)
                        .py(9.0)
                        .gap(8.0)
                        .center_y()
                        .radius(t.box_radius)
                        .fill(t.boxed)
                        .border(0.5, t.sep)
                        .child(text(mark).font(TextStyle::new(t.fs_small, MEDIUM)).color(col_c))
                        .child(text(txt).font(t.font_small()).color(t.text)),
                );
                shown += 1;
                if shown >= 20 {
                    break;
                }
            }
        }
        if shown == 0 {
            col_el = col_el.child(t.small("Checkpoints appear automatically as turns, approvals, and pin batches complete."));
        }
    } else {
        col_el = col_el.child(t.small("No checkpoints recorded yet."));
    }
    col_el.scroll(ScrollSpec::default())
}

fn pin_composer_bar(s: &App, t: &Theme, sid: &str) -> El {
    let sid_add = sid.to_string();
    let sid_submit = sid.to_string();
    let path_in = t
        .field(&s.pin_path, "File path (e.g. src/main.rs)", |s: &mut App| &mut s.pin_path)
        .key("hybrid-pin-path")
        .w(220.0);
    let lines_in = t
        .field(&s.pin_lines, "Lines (42-44)", |s: &mut App| &mut s.pin_lines)
        .key("hybrid-pin-lines")
        .w(104.0);
    let note_in = t
        .field_submit(
            &s.pin_note,
            "Pin directive for this location…",
            |s: &mut App| &mut s.pin_note,
            move |s: &mut App, _: &mut Tx| s.submit_review_pin(&sid_submit),
        )
        .key("hybrid-pin-note")
        .grow(1.0)
        .min_w(0.0);

    row()
        .key("hybrid-pin-composer")
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(8.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([0.5, 0.0, 0.0, 0.0], t.sep)
        .child(path_in)
        .child(lines_in)
        .child(note_in)
        .child(
            t.button("Add Pin", Btn::Primary, None, move |s: &mut App| s.submit_review_pin(&sid_add))
                .key("hybrid-add-pin"),
        )
}

fn pin_batch_inspector(s: &App, t: &Theme, sid: &str) -> El {
    let pins = s.session_review_pins(sid);
    let queued_n = pins.iter().filter(|p| p.status == ReviewPinStatus::Queued).count();
    let applied_n = pins.iter().filter(|p| p.status == ReviewPinStatus::Applied).count();

    let header = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
        .child(text(format!("Pin Batch ({queued_n})")).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).grow(1.0))
        .child(t.small(format!("{applied_n} applied")));

    let mut items = col().w_full().padding(10.0).gap(8.0);
    if pins.is_empty() {
        items = items.child(
            col()
                .w_full()
                .padding(12.0)
                .gap(4.0)
                .radius(t.box_radius)
                .fill(t.boxed)
                .border(0.5, t.sep)
                .child(text("No pins queued").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text2))
                .child(
                    text("Pick a file, enter a line range and directive below, then apply all pins in one pass. Syncs with iOS.")
                        .font(t.font_small())
                        .color(t.text3)
                        .wrap(),
                ),
        );
    } else {
        for (i, p) in pins.iter().enumerate() {
            let sid_rm = sid.to_string();
            let pid_rm = p.pin_id.clone();
            let (col_c, status_lbl) = match p.status {
                ReviewPinStatus::Queued => (t.accent_text, "Queued"),
                ReviewPinStatus::Applying => (t.pr, "Applying…"),
                ReviewPinStatus::Applied => (t.ok, "Applied"),
            };
            let loc = if p.start_line == 0 {
                p.path.clone()
            } else if p.end_line <= p.start_line {
                format!("{}:{}", p.path, p.start_line)
            } else {
                format!("{}:{}-{}", p.path, p.start_line, p.end_line)
            };
            let num_h = 18.0;
            let mut top = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    row()
                        .size(num_h, num_h)
                        .radius(num_h / 2.0)
                        .center()
                        .fill(col_c.alpha(0.18))
                        .child(text(format!("{}", i + 1)).font(TextStyle::new(10.0, MEDIUM)).color(col_c)),
                )
                .child(text(clip(&loc, 26)).font(mono_small_font(t)).color(t.text).grow(1.0).min_w(0.0).truncate())
                .child(text(status_lbl).font(TextStyle::new(10.5, MEDIUM)).color(col_c));
            if p.status == ReviewPinStatus::Queued {
                top = top.child(
                    t.icon_act(&ic::CLOSE, "Remove pin", move |s: &mut App| s.remove_review_pin(&sid_rm, &pid_rm))
                        .key(format!("rm-pin-{}", p.pin_id)),
                );
            }
            let mut card = col()
                .key(format!("batch-pin-{}", p.pin_id))
                .w_full()
                .padding(10.0)
                .gap(6.0)
                .radius(t.box_radius)
                .fill(t.boxed)
                .border(0.5, col_c.alpha(0.32))
                .child(top);
            if let Some(snip) = &p.snippet {
                card = card.child(
                    col()
                        .w_full()
                        .px(8.0)
                        .py(6.0)
                        .radius(t.btn_radius)
                        .fill(t.code_bg)
                        .child(text(clip(snip, 160)).font(mono_small_font(t)).color(t.text2).wrap()),
                );
            }
            card = card.child(text(&p.note).font(t.font_small()).color(t.text).wrap());
            items = items.child(card);
        }
    }

    let sid_apply = sid.to_string();
    let apply_label = format!("Apply {queued_n} Pin{}", if queued_n == 1 { "" } else { "s" });
    let apply_btn = if queued_n > 0 {
        t.button(&apply_label, Btn::Primary, None, move |s: &mut App| s.apply_review_pins(&sid_apply))
            .key("hybrid-apply-pins")
            .w_full()
            .center()
    } else {
        t.button_dimmed(&apply_label, Btn::Default, None)
            .key("hybrid-apply-pins")
            .w_full()
            .center()
    };

    let footer = col()
        .w_full()
        .padding(10.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], t.sep)
        .child(apply_btn);

    col()
        .key("hybrid-pin-inspector")
        .w(288.0)
        .min_w(288.0)
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar_bottom)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.pane_edge)
        .child(header)
        .child(items.grow(1.0).min_h(0.0).scroll(ScrollSpec::default()))
        .child(footer)
}

// ---------------------------------------------------------------------------
// State 3: L1→L2 Live Pin Execution + Expanded Raw ACP Trace
// ---------------------------------------------------------------------------

fn l2_live_trace(s: &App, t: &Theme, k: &Kit) -> El {
    let Some(sess) = s.current().cloned() else {
        return col()
            .key("hybrid-l2-empty")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .center()
            .child(text("Select a session from the left rail to inspect its live trace.").font(t.font()).color(t.text2));
    };

    let sid = sess.session_id.clone();
    let pins = s.session_review_pins(&sid);

    let mut stage = col()
        .key("hybrid-l2-stage")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(t.content);

    if !pins.is_empty() {
        let mut pin_strip = row()
            .key("hybrid-l2-pin-strip")
            .w_full()
            .px(14.0)
            .py(8.0)
            .gap(6.0)
            .center_y()
            .fill(t.toolbar)
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep);
        for (i, p) in pins.iter().take(4).enumerate() {
            let (mark, col_c) = match p.status {
                ReviewPinStatus::Applied => ("✓", t.ok),
                ReviewPinStatus::Applying => ("●", t.accent_text),
                ReviewPinStatus::Queued => ("○", t.text3),
            };
            pin_strip = pin_strip.child(
                row()
                    .h(22.0)
                    .px(8.0)
                    .gap(5.0)
                    .center_y()
                    .radius(t.btn_radius)
                    .fill(col_c.alpha(0.12))
                    .border(0.5, col_c.alpha(0.30))
                    .child(text(format!("{mark} Pin {} · {}", i + 1, clip(&p.note, 22))).font(TextStyle::new(11.0, MEDIUM)).color(col_c)),
            );
        }
        stage = stage.child(pin_strip);
    }

    let l2_header = row()
        .key("hybrid-l2-header")
        .w_full()
        .h(38.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
        .child(kind_badge("L2 · Live Trace", t.pr))
        .child(t.small("Full append-only event log, tool calls, rewind & steering").grow(1.0))
        .child(
            t.small_button_tx("Back to L1 ▾", |s: &mut App, tx: &mut Tx| {
                s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                tx.settle();
            })
            .key("hybrid-l2-collapse")
            .label("Back to L1 Canvas"),
        );

    stage
        .child(l2_header)
        .child(crate::session::screen(s, &sid, t, k).grow(1.0).min_h(0.0))
}
