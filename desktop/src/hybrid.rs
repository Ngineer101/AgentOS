//! Unified Hybrid workspace: Semantic Zoom (`L0 Decisions` · `L1 Artifact Canvas` ·
//! `L2 Live Trace`) combining cross-session decision triage, spatial review pins,
//! and on-demand raw ACP trace inspection.
//!
//! Security invariants enforced visually and functionally:
//! - Host approvals (`PendingApproval`) are strictly separated from untrusted agent
//!   choices (`AgentDecision`): distinct amber/red host-verified surface, explicit
//!   button confirmation (no accidental `Return` confirm), and `admin` gating for
//!   `Always Allow` and `desktop_only` proposals.

use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::{App, Conn, HybridAltitude, HybridArtifactTab, Screen, Status};
use crate::view::clip;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use rune_kit::{Kit, TextInput};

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
// Top Altitude Bar (L0 Decisions · L1 Artifact Canvas · L2 Live Trace)
// ---------------------------------------------------------------------------

fn altitude_bar(s: &App, t: &Theme, blocking_count: usize) -> El {
    let mac = t.mac();
    let alt = s.hybrid_altitude;
    let sess_name = s.current().map(|x| clip(&s.session_title(x), 28));

    let seg = |key: &str, code: &str, label: &str, badge: Option<(String, Color)>, active: bool, active_bg: Color, target: HybridAltitude| {
        let fg = if active { Color::WHITE } else { t.text2 };
        let code_fg = if active {
            Color::WHITE
        } else if target == HybridAltitude::L2Trace {
            t.pr
        } else {
            t.text3
        };
        let mut r = row()
            .key(key.to_string())
            .h(26.0)
            .px(11.0)
            .gap(6.0)
            .center_y()
            .radius(t.btn_radius)
            .role("tab")
            .label(format!("{code} {label}"))
            .checked(active)
            .focusable(true)
            .on_press(move |s: &mut App, tx: &mut Tx| {
                s.set_hybrid_altitude(target);
                tx.settle();
            })
            .child(text(code).font(TextStyle::new(t.fs_small - 0.5, MEDIUM)).color(code_fg))
            .child(text(label).font(TextStyle::new(t.fs_small + 0.5, if active { MEDIUM } else { 400.0 })).color(fg));
        if let Some((b_txt, b_col)) = badge {
            r = r.child(
                row()
                    .h(16.0)
                    .px(6.0)
                    .center()
                    .radius(8.0)
                    .fill(if active { Color::BLACK.alpha(0.28) } else { b_col.alpha(0.22) })
                    .child(text(b_txt).font(TextStyle::new(10.5, MEDIUM)).color(if active { Color::WHITE } else { b_col })),
            );
        }
        if active {
            r.fill(active_bg)
        } else {
            r.hover(Color::WHITE.alpha(0.07))
        }
    };

    let switcher = row()
        .key("hybrid-altitude-switcher")
        .gap(3.0)
        .padding(3.0)
        .radius(t.box_radius)
        .fill(Color::BLACK.alpha(0.32))
        .border(0.5, t.sep)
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
            "Artifact Canvas",
            None,
            alt == HybridAltitude::L1Canvas,
            t.accent,
            HybridAltitude::L1Canvas,
        ))
        .child(seg(
            "alt-l2",
            "L2",
            "Live Trace",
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

    let classic_btn = row()
        .key("hybrid-exit")
        .h(26.0)
        .px(10.0)
        .gap(5.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(t.control)
        .border(0.5, t.sep)
        .role("button")
        .label("Classic View")
        .hover(Color::WHITE.alpha(0.14))
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.set_hybrid_mode(false);
            tx.settle();
        })
        .child(text("Classic").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text));

    let conn_pill = match &s.conn {
        Conn::Connected => row()
            .h(22.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(11.0)
            .fill(t.ok.alpha(0.12))
            .child(el().size(6.0, 6.0).radius(3.0).fill(t.ok))
            .child(text(if s.admin { "Local Admin" } else { "Paired Device" }).font(TextStyle::new(11.0, MEDIUM)).color(t.ok)),
        _ => row()
            .h(22.0)
            .px(8.0)
            .center_y()
            .radius(11.0)
            .fill(t.warn.alpha(0.14))
            .child(text("Offline").font(TextStyle::new(11.0, MEDIUM)).color(t.warn)),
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
        .border_sides([0.0, 0.0, 0.5, 0.0], Color::BLACK.alpha(0.55))
        .window_drag()
        .child(left)
        .child(el().grow(1.0))
        .child(switcher)
        .child(el().grow(1.0))
        .child(conn_pill)
        .child(classic_btn);

    if !mac {
        bar = bar.children(crate::view::window_buttons(t));
    }
    bar
}

// ---------------------------------------------------------------------------
// Persistent Left L0 Ambient Mission Rail
// ---------------------------------------------------------------------------

fn ambient_rail(s: &App, t: &Theme, stack: &[DecisionItem<'_>]) -> El {
    let live_sessions: Vec<&Session> = s
        .sessions
        .iter()
        .filter(|x| x.archived_at.is_none())
        .take(12)
        .collect();

    let header = row()
        .w_full()
        .px(14.0)
        .pt(14.0)
        .pb(8.0)
        .center_y()
        .child(text("ALL AGENTS · L0").font(TextStyle::new(10.5, MEDIUM)).color(t.text3).grow(1.0))
        .child(
            text(format!("{} blocking", stack.len()))
                .font(TextStyle::new(11.0, MEDIUM))
                .color(if stack.is_empty() { t.text3 } else { t.accent_text }),
        );

    let mut tiles = col().key("hybrid-l0-rail-list").w_full().gap(6.0).px(10.0);
    if live_sessions.is_empty() {
        tiles = tiles.child(
            col()
                .padding(12.0)
                .radius(t.box_radius)
                .fill(t.card)
                .border(0.5, t.card_border)
                .gap(4.0)
                .child(text("No active sessions").font(t.font()).color(t.text2))
                .child(text("Press New Session to start an agent.").font(t.font_small()).color(t.text3)),
        );
    } else {
        for x in live_sessions {
            tiles = tiles.child(ambient_tile(s, t, x));
        }
    }

    let mut rail = col()
        .key("hybrid-l0-rail")
        .w(272.0)
        .min_w(272.0)
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar_bottom)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.sep)
        .child(header)
        .child(tiles.grow(1.0).min_h(0.0).scroll(ScrollSpec::default()));

    // Non-blocking incoming approval card when you are focused in L1/L2.
    if s.hybrid_altitude != HybridAltitude::L0Decisions {
        if let Some(a) = s.approvals.first() {
            rail = rail.child(incoming_approval_card(s, t, a));
        }
    }

    let footer = row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.sep)
        .center_y()
        .child(text("Sandbox").font(t.font_small()).color(t.text3).grow(1.0))
        .child(text("OS isolated").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.ok));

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

    let (ring_col, badge_txt, sub_txt) = if has_approval {
        (t.warn, Some(("APPROVE".to_string(), t.warn)), "Waiting host approval".to_string())
    } else if has_fork {
        (t.accent, Some(("CHOICE".to_string(), t.accent)), "Paused · Pick option".to_string())
    } else if applying > 0 {
        (t.pr, Some((format!("Applying {applying}"), t.pr)), "Applying spatial pins…".to_string())
    } else if queued > 0 {
        (t.accent, Some((format!("{queued} pin{}", if queued == 1 { "" } else { "s" }), t.accent)), "Queued for L1 review".to_string())
    } else if status == Status::Working {
        (t.ok, Some(("LIVE".to_string(), t.ok)), "Running autonomously".to_string())
    } else if status == Status::Failed {
        (t.danger, Some(("FAILED".to_string(), t.danger)), x.state_reason.clone().unwrap_or_else(|| "Session failed".into()))
    } else {
        (t.text3, None, format!("{} · Idle", x.agent.display_name()))
    };

    let ring = row()
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .fill(ring_col.alpha(0.14))
        .border(1.5, ring_col)
        .child(el().size(7.0, 7.0).radius(3.5).fill(ring_col));

    let mut top_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(text(clip(&s.session_title(x), 20)).font(TextStyle::new(t.fs - 0.5, MEDIUM)).color(if selected { Color::WHITE } else { t.text }).truncate().grow(1.0).min_w(0.0));

    if let Some((b, c)) = badge_txt {
        top_row = top_row.child(
            row()
                .px(5.0)
                .py(1.0)
                .radius(4.0)
                .fill(c.alpha(0.18))
                .child(text(b).font(TextStyle::new(9.5, MEDIUM)).color(c)),
        );
    }

    let sid = x.session_id.clone();
    let mut tile = row()
        .key(format!("l0-tile-{}", x.session_id))
        .w_full()
        .padding(10.0)
        .gap(10.0)
        .center_y()
        .radius(t.card_radius)
        .role("button")
        .label(format!("Open {} in L1", s.session_title(x)))
        .focusable(true)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.open_session(&sid);
            s.set_hybrid_altitude(HybridAltitude::L1Canvas);
            tx.settle();
        })
        .child(ring)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(top_row)
                .child(text(sub_txt).font(t.font_small()).color(t.text2).truncate()),
        );

    if selected {
        tile = tile.fill(t.accent.alpha(0.14)).border(1.0, t.accent.alpha(0.45));
    } else {
        tile = tile.fill(t.card).border(0.5, t.card_border).hover(t.row_hover);
    }
    tile
}

fn incoming_approval_card(s: &App, t: &Theme, a: &PendingApproval) -> El {
    let desktop_only = a.arguments.get("desktop_only").and_then(|v| v.as_bool()).unwrap_or(false);
    let can_approve = !desktop_only || s.admin;
    let id_ok = a.approval_id.clone();
    let summary = a.summary.as_deref().unwrap_or(&a.tool);
    let mut actions = row().w_full().gap(6.0);
    if can_approve {
        actions = actions.child(
            row()
                .key(format!("rail-approve-{}", a.approval_id))
                .grow(1.0)
                .min_w(0.0)
                .h(24.0)
                .center()
                .radius(t.btn_radius)
                .fill(t.warn)
                .role("button")
                .label("Allow Once")
                .on_press(move |s: &mut App| s.respond(&id_ok, true))
                .child(text("Allow Once").font(TextStyle::new(11.0, MEDIUM)).color(Color::BLACK)),
        );
    } else {
        actions = actions.child(
            text("Approve on local desktop")
                .font(TextStyle::new(10.5, MEDIUM))
                .color(t.warn)
                .grow(1.0)
                .min_w(0.0),
        );
    }
    actions = actions.child(
        row()
            .key("rail-jump-l0")
            .h(24.0)
            .px(8.0)
            .center()
            .radius(t.btn_radius)
            .fill(t.control)
            .role("button")
            .label("Open L0")
            .on_press(|s: &mut App| s.set_hybrid_altitude(HybridAltitude::L0Decisions))
            .child(text("L0").font(TextStyle::new(11.0, MEDIUM)).color(t.text)),
    );

    col()
        .key("hybrid-incoming-approval")
        .mx(10.0)
        .mb(10.0)
        .padding(11.0)
        .gap(7.0)
        .radius(t.card_radius)
        .fill(t.warn.alpha(0.10))
        .border(1.0, t.warn.alpha(0.35))
        .child(text("HOST APPROVAL").font(TextStyle::new(10.0, MEDIUM)).color(t.warn))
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
        return main.child(
            col()
                .grow(1.0)
                .w_full()
                .center()
                .gap(10.0)
                .child(icon(&ic::CHECK, 28.0).color(t.ok))
                .child(text("Decision Stack Clear").font(TextStyle::new(18.0, MEDIUM)).color(t.text))
                .child(text("No host approvals, agent forks, or queued review pins are blocking your agents.").font(t.font()).color(t.text2))
                .child(
                    t.button_tx("Open L1 Artifact Canvas", Btn::Primary, None, |s: &mut App, tx: &mut Tx| {
                        s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                        tx.settle();
                    })
                    .key("l0-empty-open-l1"),
                ),
        );
    }

    let sel = s.hybrid_decision_idx.min(stack.len() - 1);

    let mut strip = row()
        .key("l0-queue-strip")
        .w_full()
        .px(24.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.sep);
    for (idx, item) in stack.iter().enumerate() {
        let (dot_col, label) = match item {
            DecisionItem::HostApproval(a) => (t.warn, clip(&a.tool, 22)),
            DecisionItem::AgentFork(d) => (t.accent, clip(&d.title, 24)),
            DecisionItem::PinReview(x, n) => (t.ok, format!("{} ({n} pins)", clip(&s.session_title(x), 18))),
        };
        let active = idx == sel;
        let pill = row()
            .key(format!("l0-pill-{idx}"))
            .h(28.0)
            .px(10.0)
            .gap(7.0)
            .center_y()
            .radius(t.btn_radius)
            .fill(if active { dot_col.alpha(0.18) } else { t.card })
            .border(if active { 1.0 } else { 0.5 }, if active { dot_col.alpha(0.6) } else { t.card_border })
            .role("button")
            .label(format!("Decision {}: {}", idx + 1, label))
            .on_press(move |s: &mut App| s.hybrid_decision_idx = idx)
            .child(el().size(7.0, 7.0).radius(3.5).fill(dot_col))
            .child(text(label).font(TextStyle::new(t.fs_small, if active { MEDIUM } else { 400.0 })).color(if active { Color::WHITE } else { t.text2 }));
        strip = strip.child(pill);
    }
    main = main.child(strip);

    let detail = match &stack[sel] {
        DecisionItem::HostApproval(a) => l0_host_approval_card(s, t, a, sel + 1, stack.len()),
        DecisionItem::AgentFork(d) => l0_agent_fork_card(s, t, k, d, sel + 1, stack.len()),
        DecisionItem::PinReview(x, count) => l0_pin_review_card(s, t, x, *count, sel + 1, stack.len()),
    };

    main.child(detail.grow(1.0).min_h(0.0).scroll(ScrollSpec::default()))
}

/// Host-verified security boundary card (amber/red, strict `admin` enforcement,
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
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(5.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            row()
                                .px(8.0)
                                .py(2.0)
                                .radius(5.0)
                                .fill(t.warn.alpha(0.18))
                                .border(0.5, t.warn.alpha(0.4))
                                .child(text("HOST APPROVAL · VERIFIED").font(TextStyle::new(10.5, MEDIUM)).color(t.warn)),
                        )
                        .child(text(format!("{pos} of {total} · {} · {}", a.connector_name, a.tool)).font(t.font_small()).color(t.text2)),
                )
                .child(text(summary).font(TextStyle::new(19.0, MEDIUM)).color(t.text).wrap()),
        )
        .child(
            t.button_tx("Inspect Session (L1)", Btn::Default, None, move |s: &mut App, tx: &mut Tx| {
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
        .child(icon(&ic::WARN, 16.0).color(t.warn))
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
        .padding(14.0)
        .gap(6.0)
        .radius(t.box_radius)
        .fill(t.code_bg)
        .border(0.5, t.card_border)
        .child(text("EXACT HOST PARAMETERS").font(TextStyle::new(10.0, MEDIUM)).color(t.text3))
        .child(text(clip(&args_pretty, 1400)).font(mono_small_font(t)).color(t.text).wrap());

    let id_deny = a.approval_id.clone();
    let id_ok = a.approval_id.clone();
    let mut actions = row().w_full().gap(10.0).center_y().pt(8.0);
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
                .px(12.0)
                .py(6.0)
                .radius(t.btn_radius)
                .fill(t.warn.alpha(0.14))
                .child(text("Approve on local desktop").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.warn)),
        );
    }

    col()
        .key(format!("l0-host-approval-{}", a.approval_id))
        .w_full()
        .padding(28.0)
        .gap(16.0)
        .child(header)
        .child(boundary)
        .child(payload_box)
        .child(actions)
}

/// Untrusted structured choice card from `agenthost__ask_decision` (blue accent,
/// zero host privileges — pure prompt-reply steering).
fn l0_agent_fork_card(s: &App, t: &Theme, k: &Kit, d: &AgentDecision, pos: usize, total: usize) -> El {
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
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(5.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            row()
                                .px(8.0)
                                .py(2.0)
                                .radius(5.0)
                                .fill(t.accent.alpha(0.18))
                                .border(0.5, t.accent.alpha(0.4))
                                .child(text("AGENT FORK · UNTRUSTED CHOICE").font(TextStyle::new(10.5, MEDIUM)).color(t.accent_text)),
                        )
                        .child(text(format!("{pos} of {total} · Pure prompt reply (no host privilege)")).font(t.font_small()).color(t.text2)),
                )
                .child(text(&d.title).font(TextStyle::new(20.0, MEDIUM)).color(t.text).wrap()),
        )
        .child(
            t.button_tx("Zoom into L1 Artifact ↗", Btn::Default, None, move |s: &mut App, tx: &mut Tx| {
                s.open_session(&sid);
                s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                tx.settle();
            })
            .key("l0-fork-zoom-l1"),
        );

    let summary = col()
        .w_full()
        .padding(14.0)
        .radius(t.box_radius)
        .fill(t.card)
        .border(0.5, t.card_border)
        .child(text(&d.summary).font(t.font()).color(t.text2).wrap());

    let mut opts_row = row().w_full().gap(14.0);
    for (i, opt) in d.options.iter().enumerate() {
        let is_selected = chosen_id.as_deref() == Some(opt.id.as_str());
        let did = d.decision_id.clone();
        let oid = opt.id.clone();
        let mut card = col()
            .key(format!("fork-opt-{}-{}", d.decision_id, opt.id))
            .grow(1.0)
            .min_w(0.0)
            .padding(16.0)
            .gap(10.0)
            .radius(t.card_radius)
            .fill(if is_selected { t.accent.alpha(0.10) } else { t.card })
            .border(if is_selected { 1.5 } else { 0.5 }, if is_selected { t.accent } else { t.card_border })
            .role("button")
            .label(format!("Option {}: {}", i + 1, opt.label))
            .focusable(true)
            .on_press(move |s: &mut App| {
                s.hybrid_option_pick.insert(did.clone(), oid.clone());
            });

        let mut title_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                row()
                    .size(20.0, 20.0)
                    .radius(5.0)
                    .center()
                    .fill(if is_selected { t.accent } else { t.control })
                    .child(text(format!("{}", i + 1)).font(TextStyle::new(11.0, MEDIUM)).color(Color::WHITE)),
            )
            .child(text(&opt.label).font(TextStyle::new(t.fs + 1.0, MEDIUM)).color(t.text).grow(1.0).min_w(0.0).wrap());
        if opt.recommended {
            title_row = title_row.child(
                row()
                    .px(7.0)
                    .py(2.0)
                    .radius(9.0)
                    .fill(t.ok.alpha(0.16))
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
                        .radius(5.0)
                        .fill(Color::WHITE.alpha(0.07))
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

    let note_field = TextInput::new(&s.hybrid_decision_note)
        .placeholder("Optional steering note to send with your choice…")
        .on_edit(|s: &mut App| &mut s.hybrid_decision_note)
        .build(k)
        .key("hybrid-decision-note")
        .grow(1.0)
        .min_w(0.0);

    let did_defer = d.decision_id.clone();
    let did_confirm = d.decision_id.clone();
    let confirm_opt = chosen_id.clone();

    let footer = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .pt(6.0)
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
        .padding(28.0)
        .gap(16.0)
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

    let mut list = col().w_full().gap(8.0);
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
                .padding(12.0)
                .gap(4.0)
                .radius(t.box_radius)
                .fill(t.card)
                .border(0.5, t.card_border)
                .child(text(format!("Pin {} · {loc}", i + 1)).font(mono_small_font(t)).color(t.accent_text))
                .child(text(&p.note).font(t.font()).color(t.text).wrap()),
        );
    }

    col()
        .key(format!("l0-pin-review-{}", x.session_id))
        .w_full()
        .padding(28.0)
        .gap(16.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(text(format!("SPATIAL REVIEW · {pos} of {total}")).font(TextStyle::new(10.5, MEDIUM)).color(t.ok))
                        .child(text(format!("{} — {count} queued pin{}", s.session_title(x), if count == 1 { "" } else { "s" })).font(TextStyle::new(19.0, MEDIUM)).color(t.text)),
                )
                .child(
                    t.button_tx("Open in L1 Canvas", Btn::Default, None, move |s: &mut App, tx: &mut Tx| {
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
            .child(text("Select a session from the L0 rail to inspect its artifacts.").font(t.font()).color(t.text2));
    };

    let sid = sess.session_id.clone();
    let pins = s.session_review_pins(&sid);
    let queued_n = pins.iter().filter(|p| p.status == ReviewPinStatus::Queued).count();
    let tool_calls = s
        .transcripts
        .get(&sid)
        .map(|tr| tr.events.iter().filter(|e| e.kind == EventType::ToolCall).count())
        .unwrap_or(0);

    let milestone_bar = row()
        .key("hybrid-l1-milestones")
        .w_full()
        .h(44.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.sep)
        .child(milestone_strip(t, &sess, queued_n))
        .child(el().grow(1.0))
        .child(artifact_subtabs(s, t));

    let artifact_surface = match s.hybrid_artifact_tab {
        HybridArtifactTab::Diff => l1_diff_surface(s, t, k, &sid),
        HybridArtifactTab::Files => l1_files_surface(s, t, &sid),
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
                .child(pin_composer_bar(s, t, k, &sid)),
        )
        .child(pin_batch_inspector(s, t, &sid));

    let l2_dock = row()
        .key("hybrid-l2-dock")
        .w_full()
        .h(34.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .fill(Color::BLACK.alpha(0.35))
        .border_sides([1.0, 0.0, 0.0, 0.0], t.pr.alpha(0.35))
        .role("button")
        .label("Expand L2 Raw Trace")
        .focusable(true)
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.set_hybrid_altitude(HybridAltitude::L2Trace);
            tx.settle();
        })
        .child(
            row()
                .px(6.0)
                .py(2.0)
                .radius(4.0)
                .fill(t.pr.alpha(0.20))
                .child(text("L2 TRACE").font(TextStyle::new(10.0, MEDIUM)).color(t.pr)),
        )
        .child(text(format!("{tool_calls} tool calls · append-only event log")).font(t.font_small()).color(t.text2).grow(1.0))
        .child(text("Expand L2 ▲").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.pr));

    col()
        .key("hybrid-l1-stage")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(t.content)
        .child(milestone_bar)
        .child(center_and_pins)
        .child(l2_dock)
}

fn milestone_strip(t: &Theme, sess: &Session, queued_pins: usize) -> El {
    let step = |label: &str, state: &str| {
        let (fg, bg) = match state {
            "done" => (t.ok, t.ok.alpha(0.14)),
            "active" => (Color::WHITE, t.accent),
            _ => (t.text3, Color::WHITE.alpha(0.05)),
        };
        row()
            .px(8.0)
            .py(3.0)
            .radius(9.0)
            .fill(bg)
            .child(text(label).font(TextStyle::new(11.0, MEDIUM)).color(fg))
    };
    let (s1, s2, s3, s4) = match sess.state {
        SessionState::Created | SessionState::Starting => ("active", "todo", "todo", "todo"),
        SessionState::Running => ("done", "active", "todo", "todo"),
        SessionState::WaitingApproval => ("done", "done", "active", "todo"),
        SessionState::Idle if queued_pins > 0 => ("done", "done", "active", "todo"),
        SessionState::Idle => ("done", "done", "done", "active"),
        SessionState::Ended | SessionState::Failed => ("done", "done", "done", "done"),
    };
    row()
        .gap(6.0)
        .center_y()
        .child(step("1. Diagnose", s1))
        .child(text("→").font(t.font_small()).color(t.text3))
        .child(step("2. Edit", s2))
        .child(text("→").font(t.font_small()).color(t.text3))
        .child(step("3. Spatial Review", s3))
        .child(text("→").font(t.font_small()).color(t.text3))
        .child(step("4. Verify", s4))
}

fn artifact_subtabs(s: &App, t: &Theme) -> El {
    let tab = |key: &str, label: &str, which: HybridArtifactTab| {
        let active = s.hybrid_artifact_tab == which;
        row()
            .key(key.to_string())
            .px(10.0)
            .py(4.0)
            .radius(5.0)
            .fill(if active { Color::WHITE.alpha(0.12) } else { Color::TRANSPARENT })
            .role("tab")
            .label(label.to_string())
            .checked(active)
            .on_press(move |s: &mut App| {
                s.hybrid_artifact_tab = which;
                if which == HybridArtifactTab::Diff {
                    s.panel_tab = crate::model::PanelTab::Changes;
                    s.files_sync();
                } else if which == HybridArtifactTab::Files {
                    s.panel_tab = crate::model::PanelTab::Files;
                    s.files_sync();
                }
            })
            .child(text(label).font(TextStyle::new(11.5, if active { MEDIUM } else { 400.0 })).color(if active { Color::WHITE } else { t.text2 }))
    };
    row()
        .gap(2.0)
        .padding(2.0)
        .radius(t.btn_radius)
        .fill(Color::BLACK.alpha(0.28))
        .child(tab("l1-tab-diff", "Diff", HybridArtifactTab::Diff))
        .child(tab("l1-tab-files", "Files", HybridArtifactTab::Files))
        .child(tab("l1-tab-plan", "Milestones", HybridArtifactTab::Plan))
}

fn l1_diff_surface(s: &App, t: &Theme, k: &Kit, sid: &str) -> El {
    let mut file_chips = row().w_full().px(18.0).py(10.0).gap(6.0).center_y().border_sides([0.0, 0.0, 1.0, 0.0], t.sep);
    let mut paths: Vec<(String, crate::files::Change)> = s
        .browse
        .counts
        .iter()
        .map(|(p, c)| (p.clone(), *c))
        .collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));

    if paths.is_empty() {
        file_chips = file_chips.child(
            text(if s.browse.branch.is_empty() {
                "Changed files will appear here as the agent edits the workspace."
            } else {
                "Branch clean — drop a pin on any workspace file below."
            })
            .font(t.font_small())
            .color(t.text2),
        );
    } else {
        for (path, ch) in paths.iter().take(6) {
            let p_clone = path.clone();
            let short = path.rsplit('/').next().unwrap_or(path);
            let pin_count = s
                .session_review_pins(sid)
                .iter()
                .filter(|p| p.path == *path && p.status == ReviewPinStatus::Queued)
                .count();
            let mut chip = row()
                .key(format!("l1-file-chip-{path}"))
                .px(9.0)
                .py(4.0)
                .gap(6.0)
                .center_y()
                .radius(t.btn_radius)
                .fill(if s.pin_path.text == *path { t.accent.alpha(0.18) } else { t.card })
                .border(0.5, if s.pin_path.text == *path { t.accent } else { t.card_border })
                .role("button")
                .label(format!("Target pin at {path}"))
                .on_press(move |s: &mut App| {
                    s.pin_path = rune::TextEdit::new(&p_clone);
                })
                .child(text(short).font(mono_small_font(t)).color(t.text))
                .child(text(format!("+{} −{}", ch.added, ch.removed)).font(TextStyle::new(10.5, 400.0)).color(t.ok));
            if pin_count > 0 {
                chip = chip.child(
                    row()
                        .px(5.0)
                        .radius(8.0)
                        .fill(t.accent)
                        .child(text(pin_count.to_string()).font(TextStyle::new(10.0, MEDIUM)).color(Color::WHITE)),
                );
            }
            file_chips = file_chips.child(chip);
        }
    }

    let mut content = col().w_full().grow(1.0).min_h(0.0).padding(18.0).gap(10.0);
    let pins = s.session_review_pins(sid);
    if !pins.is_empty() {
        content = content.child(text("ANCHORED SPATIAL PINS ON THIS ARTIFACT").font(TextStyle::new(10.5, MEDIUM)).color(t.text3));
        for (i, p) in pins.iter().enumerate() {
            let (badge_col, status_lbl) = match p.status {
                ReviewPinStatus::Queued => (t.accent, "Queued"),
                ReviewPinStatus::Applying => (t.pr, "Applying…"),
                ReviewPinStatus::Applied => (t.ok, "Applied ✓"),
            };
            let loc = if p.start_line == 0 {
                p.path.clone()
            } else if p.end_line <= p.start_line {
                format!("{}:{}", p.path, p.start_line)
            } else {
                format!("{}:{}-{}", p.path, p.start_line, p.end_line)
            };
            let mut card = col()
                .key(format!("l1-anchor-{}", p.pin_id))
                .w_full()
                .padding(12.0)
                .gap(6.0)
                .radius(t.box_radius)
                .fill(badge_col.alpha(0.08))
                .border(1.0, badge_col.alpha(0.4))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            row()
                                .size(20.0, 20.0)
                                .radius(10.0)
                                .center()
                                .fill(badge_col)
                                .child(text(format!("{}", i + 1)).font(TextStyle::new(10.5, MEDIUM)).color(Color::WHITE)),
                        )
                        .child(text(loc).font(mono_small_font(t)).color(t.text).grow(1.0).min_w(0.0).truncate())
                        .child(text(status_lbl).font(TextStyle::new(10.5, MEDIUM)).color(badge_col)),
                );
            if let Some(snip) = &p.snippet {
                card = card.child(
                    col()
                        .w_full()
                        .padding(8.0)
                        .radius(t.btn_radius)
                        .fill(t.code_bg)
                        .child(text(clip(snip, 280)).font(mono_small_font(t)).color(t.text2).wrap()),
                );
            }
            card = card.child(text(&p.note).font(t.font()).color(t.text).wrap());
            content = content.child(card);
        }
    } else if s.browse.session.as_deref() == Some(sid) && !s.browse.diff.files().is_empty() {
        return col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(file_chips)
            .child(crate::files::changes(s, t, k).grow(1.0).min_h(0.0));
    } else {
        content = content.child(
            col()
                .w_full()
                .padding(20.0)
                .gap(6.0)
                .radius(t.card_radius)
                .fill(t.card)
                .border(0.5, t.card_border)
                .child(text("Drop your first spatial review pin below").font(TextStyle::new(t.fs + 1.0, MEDIUM)).color(t.text))
                .child(text("Pin directives to specific files and line ranges, batch them together, and apply in one pass instead of typing multi-turn chat explanations.").font(t.font_small()).color(t.text2).wrap()),
        );
    }

    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(file_chips)
        .child(content.scroll(ScrollSpec::default()))
}

fn l1_files_surface(s: &App, t: &Theme, _sid: &str) -> El {
    let mut list = col().w_full().padding(18.0).gap(5.0);
    if s.browse.paths.is_empty() {
        list = list.child(text("No workspace files loaded yet.").font(t.font_small()).color(t.text2));
    } else {
        for p in s.browse.paths.iter().take(60) {
            let p_clone = p.clone();
            list = list.child(
                row()
                    .key(format!("l1-file-row-{p}"))
                    .w_full()
                    .px(10.0)
                    .py(6.0)
                    .radius(t.row_radius)
                    .fill(t.card)
                    .hover(t.row_hover)
                    .role("button")
                    .label(format!("Pin {p}"))
                    .on_press(move |s: &mut App| {
                        s.pin_path = rune::TextEdit::new(&p_clone);
                        s.hybrid_artifact_tab = HybridArtifactTab::Diff;
                    })
                    .child(text(p).font(mono_small_font(t)).color(t.text).grow(1.0).min_w(0.0).truncate())
                    .child(text("Pin +").font(t.font_small()).color(t.accent_text)),
            );
        }
    }
    list.scroll(ScrollSpec::default())
}

fn l1_plan_surface(s: &App, t: &Theme, sid: &str) -> El {
    let mut col_el = col().w_full().padding(18.0).gap(8.0);
    col_el = col_el.child(text("SEMANTIC CHECKPOINTS").font(TextStyle::new(10.5, MEDIUM)).color(t.text3));
    if let Some(tr) = s.transcripts.get(sid) {
        let mut shown = 0usize;
        for e in active_events(&tr.events).into_iter().rev() {
            let line = match e.kind {
                EventType::TurnEnd => Some(("✓", t.ok, "Turn completed".to_string())),
                EventType::PinBatchApplied => {
                    let n = e.payload["count"].as_u64().unwrap_or(0);
                    Some(("✓", t.accent, format!("Applied {n} spatial review pin{}", if n == 1 { "" } else { "s" })))
                }
                EventType::DecisionResolved => {
                    let lbl = e.payload["option_label"].as_str().or(e.payload["option_id"].as_str()).unwrap_or("Choice resolved");
                    Some(("✓", t.accent, format!("Decision: {lbl}")))
                }
                EventType::ApprovalResolved => Some(("✓", t.warn, "Host approval resolved".to_string())),
                _ => None,
            };
            if let Some((mark, col_c, txt)) = line {
                col_el = col_el.child(
                    row()
                        .w_full()
                        .padding(10.0)
                        .gap(8.0)
                        .radius(t.box_radius)
                        .fill(t.card)
                        .border(0.5, t.card_border)
                        .child(text(mark).font(TextStyle::new(t.fs_small, MEDIUM)).color(col_c))
                        .child(text(txt).font(t.font_small()).color(t.text)),
                );
                shown += 1;
                if shown >= 12 {
                    break;
                }
            }
        }
        if shown == 0 {
            col_el = col_el.child(text("Checkpoints will populate automatically as turns and reviews complete.").font(t.font_small()).color(t.text2));
        }
    } else {
        col_el = col_el.child(text("No checkpoints recorded yet.").font(t.font_small()).color(t.text2));
    }
    col_el.scroll(ScrollSpec::default())
}

fn pin_composer_bar(s: &App, t: &Theme, k: &Kit, sid: &str) -> El {
    let sid_add = sid.to_string();
    let path_in = TextInput::new(&s.pin_path)
        .placeholder("file path (e.g. ios/Sync/EventStore.swift)")
        .on_edit(|s: &mut App| &mut s.pin_path)
        .build(k)
        .key("hybrid-pin-path")
        .w(230.0);
    let lines_in = TextInput::new(&s.pin_lines)
        .placeholder("lines (42-44)")
        .on_edit(|s: &mut App| &mut s.pin_lines)
        .build(k)
        .key("hybrid-pin-lines")
        .w(96.0);
    let note_in = TextInput::new(&s.pin_note)
        .placeholder("Directive for this location…")
        .on_edit(|s: &mut App| &mut s.pin_note)
        .build(k)
        .key("hybrid-pin-note")
        .grow(1.0)
        .min_w(0.0);

    row()
        .key("hybrid-pin-composer")
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .center_y()
        .fill(t.toolbar)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.sep)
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
        .px(14.0)
        .py(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.sep)
        .child(text(format!("Pin Batch ({queued_n})")).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).grow(1.0))
        .child(text(format!("{applied_n} applied")).font(t.font_small()).color(t.ok));

    let mut items = col().w_full().padding(10.0).gap(8.0);
    if pins.is_empty() {
        items = items.child(text("Queued spatial pins appear here and sync with your iPhone.").font(t.font_small()).color(t.text3).wrap());
    } else {
        for (i, p) in pins.iter().enumerate() {
            let sid_rm = sid.to_string();
            let pid_rm = p.pin_id.clone();
            let col_c = match p.status {
                ReviewPinStatus::Queued => t.accent,
                ReviewPinStatus::Applying => t.pr,
                ReviewPinStatus::Applied => t.ok,
            };
            let loc = if p.start_line == 0 {
                p.path.clone()
            } else {
                format!("{}:{}", p.path, p.start_line)
            };
            let mut top = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text(format!("{} · {}", i + 1, clip(&loc, 24))).font(mono_small_font(t)).color(col_c).grow(1.0).min_w(0.0).truncate());
            if p.status == ReviewPinStatus::Queued {
                top = top.child(
                    row()
                        .key(format!("rm-pin-{}", p.pin_id))
                        .px(5.0)
                        .py(1.0)
                        .radius(4.0)
                        .role("button")
                        .label("Remove pin")
                        .hover(Color::WHITE.alpha(0.1))
                        .on_press(move |s: &mut App| s.remove_review_pin(&sid_rm, &pid_rm))
                        .child(text("✕").font(TextStyle::new(10.0, MEDIUM)).color(t.text3)),
                );
            }
            items = items.child(
                col()
                    .key(format!("batch-pin-{}", p.pin_id))
                    .w_full()
                    .padding(10.0)
                    .gap(4.0)
                    .radius(t.box_radius)
                    .fill(col_c.alpha(0.08))
                    .border(0.5, col_c.alpha(0.32))
                    .child(top)
                    .child(text(&p.note).font(t.font_small()).color(t.text).wrap()),
            );
        }
    }

    let sid_apply = sid.to_string();
    let footer = col()
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.sep)
        .child(
            t.button(
                &format!("Apply {queued_n} Pin{}", if queued_n == 1 { "" } else { "s" }),
                if queued_n > 0 { Btn::Primary } else { Btn::Default },
                None,
                move |s: &mut App| s.apply_review_pins(&sid_apply),
            )
            .key("hybrid-apply-pins"),
        );

    col()
        .key("hybrid-pin-inspector")
        .w(292.0)
        .min_w(292.0)
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar_bottom)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.sep)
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
            .child(text("Select a session from the L0 rail to inspect its L2 live trace.").font(t.font()).color(t.text2));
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
            .px(18.0)
            .py(10.0)
            .gap(8.0)
            .center_y()
            .fill(t.toolbar)
            .border_sides([0.0, 0.0, 1.0, 0.0], t.sep);
        for (i, p) in pins.iter().take(4).enumerate() {
            let (mark, col_c) = match p.status {
                ReviewPinStatus::Applied => ("✓", t.ok),
                ReviewPinStatus::Applying => ("●", t.accent),
                ReviewPinStatus::Queued => ("○", t.text3),
            };
            pin_strip = pin_strip.child(
                row()
                    .px(9.0)
                    .py(4.0)
                    .gap(5.0)
                    .center_y()
                    .radius(10.0)
                    .fill(col_c.alpha(0.14))
                    .border(0.5, col_c.alpha(0.4))
                    .child(text(format!("{mark} Pin {} · {}", i + 1, clip(&p.note, 22))).font(TextStyle::new(11.0, MEDIUM)).color(col_c)),
            );
        }
        stage = stage.child(pin_strip);
    }

    let l2_header = row()
        .key("hybrid-l2-header")
        .w_full()
        .h(38.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .fill(Color::BLACK.alpha(0.32))
        .border_sides([1.5, 0.0, 1.0, 0.0], t.pr.alpha(0.45))
        .child(
            row()
                .px(7.0)
                .py(2.0)
                .radius(4.0)
                .fill(t.pr.alpha(0.22))
                .child(text("L2 · LIVE ACP TRACE").font(TextStyle::new(10.5, MEDIUM)).color(t.pr)),
        )
        .child(text("Full append-only event log, tool calls, rewind & steering").font(t.font_small()).color(t.text2).grow(1.0))
        .child(
            row()
                .key("hybrid-l2-collapse")
                .px(9.0)
                .py(3.0)
                .radius(t.btn_radius)
                .fill(t.control)
                .role("button")
                .label("Back to L1 Canvas")
                .on_press(|s: &mut App, tx: &mut Tx| {
                    s.set_hybrid_altitude(HybridAltitude::L1Canvas);
                    tx.settle();
                })
                .child(text("Collapse to L1 ▾").font(TextStyle::new(11.0, MEDIUM)).color(t.text)),
        );

    stage
        .child(l2_header)
        .child(crate::session::screen(s, &sid, t, k).grow(1.0).min_h(0.0))
}
