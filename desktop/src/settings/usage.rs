//! `Settings -> Usage`: deep token usage, context overhead, MCP/skills
//! attribution, and per-session technical forensics (protocol 31).

use crate::home::{compact_tokens, day_label, span, utc_offset_ms, Range};
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::{App, SessionUsageFilter, SessionUsageSort, Tab, UsageSubTab};
use agenthost_proto::*;
use rune::color::hex;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};

use super::{filter_field, footnote, form_row, local_only, popup_button, sub_text, title_block, toolbar};

// ---------------------------------------------------------------------------
// Monochrome palette + minimal muted status hints (matches Home)
// ---------------------------------------------------------------------------

fn mono(a: f32) -> Color {
    Color::WHITE.alpha(a)
}

fn pill_fg() -> Color {
    mono(0.78)
}

fn pill_bg() -> Color {
    mono(0.08)
}

// 5-step monochrome luminance ramp for token & startup context breakdowns.
fn step_1() -> Color {
    mono(0.78)
}
fn step_2() -> Color {
    mono(0.54)
}
fn step_3() -> Color {
    mono(0.38)
}
fn step_4() -> Color {
    mono(0.26)
}
fn step_5() -> Color {
    mono(0.16)
}

/// Muted brick-coral for cache-bust bars and danger status dots.
fn status_danger_bar(t: &Theme) -> Color {
    hex("#c95b54").unwrap_or(t.danger)
}
/// Readable muted coral for cache-bust and error labels.
fn status_danger_text(t: &Theme) -> Color {
    hex("#d9736c").unwrap_or(t.danger)
}
/// Muted amber for compaction bars and subtle MCP alert chrome.
fn status_warn_bar(t: &Theme) -> Color {
    hex("#c98e3e").unwrap_or(t.warn)
}
/// Readable muted amber for MCP bloat, alert counts, and compaction labels.
fn status_warn_text(t: &Theme) -> Color {
    hex("#d49b4b").unwrap_or(t.warn)
}

fn usage_card(t: &Theme) -> El {
    let mut c = col()
        .radius(t.box_radius)
        .fill(if t.mac() { Color::WHITE.alpha(0.035) } else { t.boxed })
        .clip_rounded(t.box_radius);
    if t.mac() {
        c = c.border(0.5, t.sep);
    } else {
        c = c.border(1.0, Color::WHITE.alpha(0.06));
    }
    c
}

fn pill(label: impl Into<String>, fg: Color, bg: Color) -> El {
    row()
        .px(7.0)
        .py(2.0)
        .center_y()
        .radius(999.0)
        .fill(bg)
        .child(text(label.into()).font(TextStyle::new(11.0, MEDIUM).lh(14.0)).color(fg))
}

fn pill_dot(label: impl Into<String>, fg: Color, bg: Color, dot: Color) -> El {
    row()
        .px(7.0)
        .py(2.0)
        .gap(5.0)
        .center_y()
        .radius(999.0)
        .fill(bg)
        .child(el().size(5.5, 5.5).radius(2.75).fill(dot))
        .child(text(label.into()).font(TextStyle::new(11.0, MEDIUM).lh(14.0)).color(fg))
}

fn dot_legend(t: &Theme, color: Color, label: impl Into<String>) -> El {
    row()
        .gap(5.0)
        .center_y()
        .child(el().size(6.0, 6.0).radius(3.0).fill(color))
        .child(t.small(label.into()))
}

fn segmented_bar(segments: &[(u64, Color)], h: f32) -> El {
    let total: u64 = segments.iter().map(|(n, _)| *n).sum();
    let mut bar = row().w_full().h(h).gap(2.0).radius(h * 0.5).clip_rounded(h * 0.5);
    if total == 0 {
        return bar.fill(Color::WHITE.alpha(0.08));
    }
    for (n, color) in segments {
        if *n > 0 {
            let w = ((*n as f64 / total as f64) * 10_000.0).round().max(1.0) as f32;
            bar = bar.child(el().grow(w).min_w(2.0).h_full().fill(*color));
        }
    }
    bar
}

fn fmt_usd(v: f64) -> String {
    if v >= 100.0 {
        format!("${v:.0}")
    } else if v >= 1.0 {
        format!("${v:.2}")
    } else if v > 0.0005 {
        format!("${v:.3}")
    } else {
        "$0.00".into()
    }
}

fn fmt_bytes(b: u64) -> String {
    if b >= 1_073_741_824 {
        format!("{:.1} GB", b as f64 / 1_073_741_824.0)
    } else if b >= 1_048_576 {
        format!("{:.1} MB", b as f64 / 1_048_576.0)
    } else if b >= 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{b} B")
    }
}

fn fmt_ms(ms: i64) -> String {
    if ms >= 10_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if ms >= 1_000 {
        format!("{:.2}s", ms as f64 / 1000.0)
    } else {
        format!("{ms}ms")
    }
}

fn delivery_label(m: McpDeliveryMode) -> &'static str {
    match m {
        McpDeliveryMode::Auto => "Auto (Harness)",
        McpDeliveryMode::ForceLazy => "Force Lazy",
        McpDeliveryMode::AlwaysEager => "Always Eager",
    }
}

fn source_label(src: TelemetrySource) -> &'static str {
    match src {
        TelemetrySource::ClaudeJsonl => "Claude JSONL",
        TelemetrySource::CodexRollout => "Codex Rollout",
        TelemetrySource::GatewaySse => "Gateway SSE",
        TelemetrySource::Acp => "ACP",
    }
}

fn billing_pill(t: &Theme, b: BillingKind) -> El {
    match b {
        BillingKind::ApiExact => pill("API exact", pill_fg(), pill_bg()),
        BillingKind::ApiCalc => pill("API calc", pill_fg(), pill_bg()),
        BillingKind::SubEquiv => pill("Sub equiv", t.text2, mono(0.06)),
    }
}

// ---------------------------------------------------------------------------
// Entry point: full-pane Settings -> Usage view
// ---------------------------------------------------------------------------

pub(super) fn pane(s: &App, t: &Theme, pane_w: Option<f32>) -> El {
    let mac = t.mac();
    let w = pane_w.unwrap_or(1060.0);

    let ws_label = s
        .usage_ws
        .as_deref()
        .and_then(|id| s.workspaces.iter().find(|w| w.workspace_id == id))
        .map(|w| super::ws_name(w).to_string())
        .unwrap_or_else(|| "All workspaces".to_string());

    let agent_label = s
        .usage_agent
        .map(|a| a.display_name().to_string())
        .unwrap_or_else(|| "All agents".to_string());

    let ws_picker = popup_button(t, "usage-filter-ws".into(), &ws_label).on_press(|s: &mut App, tx: &mut Tx| {
        let mut menu = rune::PopupMenu::new()
            .item(rune::PopupItem::new("all", "All workspaces").checked(s.usage_ws.is_none()));
        for w in &s.workspaces {
            menu = menu.item(
                rune::PopupItem::new(w.workspace_id.clone(), super::ws_name(w).to_string())
                    .checked(s.usage_ws.as_deref() == Some(w.workspace_id.as_str())),
            );
        }
        tx.popup_menu(menu, String::from("usage-filter-ws"), |s: &mut App, picked, _| {
            if let Some(id) = picked {
                s.usage_ws = if id == "all" { None } else { Some(id.to_string()) };
                s.usage = None;
                s.usage_sel_session = None;
                s.usage_session_detail = None;
                s.usage_session_error = None;
                s.refresh_usage();
            }
        });
    });

    let agent_picker = popup_button(t, "usage-filter-agent".into(), &agent_label).on_press(|s: &mut App, tx: &mut Tx| {
        let all = [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Opencode,
            AgentKind::Antigravity,
            AgentKind::Cursor,
        ];
        let mut menu = rune::PopupMenu::new()
            .item(rune::PopupItem::new("all", "All agents").checked(s.usage_agent.is_none()));
        for a in all {
            menu = menu.item(
                rune::PopupItem::new(a.as_str(), a.display_name()).checked(s.usage_agent == Some(a)),
            );
        }
        tx.popup_menu(menu, String::from("usage-filter-agent"), |s: &mut App, picked, _| {
            if let Some(id) = picked {
                s.usage_agent = if id == "all" { None } else { AgentKind::parse(id) };
                s.usage = None;
                s.usage_sel_session = None;
                s.usage_session_detail = None;
                s.usage_session_error = None;
                s.refresh_usage();
            }
        });
    });

    let range_bar = range_segmented(s, t);
    let refresh_btn = t
        .icon_act(&ic::REFRESH, "Refresh usage", |s| s.refresh_usage())
        .key("usage-refresh");

    let lead = title_block(
        t,
        "Usage",
        Some(sub_text(t, "Tokens, context overhead & session forensics")),
    );
    let bar = toolbar(
        t,
        lead,
        vec![ws_picker, agent_picker, range_bar, refresh_btn],
        false,
    );

    // Sub-tab strip
    let alerts_n = s.usage.as_ref().map(|u| u.mcp_alerts.len()).unwrap_or(0);
    let mut subtabs = row()
        .key("usage-subtabs")
        .w_full()
        .px(if mac { 20.0 } else { 24.0 })
        .py(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
        .role("tablist");

    for st in UsageSubTab::ALL {
        let on = s.usage_subtab == st;
        let mut btn = row()
            .key(format!("usage-tab-{}", st.title().to_lowercase().replace(' ', "-")))
            .px(10.0)
            .py(5.0)
            .gap(6.0)
            .center_y()
            .radius(t.btn_radius)
            .role("tab")
            .label(st.title())
            .checked(on)
            .focusable(true)
            .on_press(move |s: &mut App| {
                s.usage_subtab = st;
                if st == UsageSubTab::Sessions && s.usage_session_detail.is_none() {
                    if let Some(sid) = s
                        .usage_sel_session
                        .clone()
                        .or_else(|| s.usage.as_ref().and_then(|u| u.sessions_list.first().map(|x| x.session_id.clone())))
                    {
                        s.select_usage_session(sid);
                    }
                }
            })
            .child(
                text(st.title())
                    .font(TextStyle::new(if mac { 12.0 } else { 13.0 }, if on { MEDIUM } else { 400.0 }))
                    .color(if on { t.text } else { t.text2 }),
            );
        if st == UsageSubTab::McpTools && alerts_n > 0 {
            btn = btn.child(pill(alerts_n.to_string(), status_warn_text(t), pill_bg()));
        }
        btn = if on {
            btn.fill(Color::WHITE.alpha(0.10))
        } else {
            btn.hover(Color::WHITE.alpha(0.05))
        };
        subtabs = subtabs.child(btn);
    }
    subtabs = subtabs
        .child(el().grow(1.0))
        .child(pill("tiktoken · native logs", t.text2, Color::WHITE.alpha(0.06)));

    // Main content
    let body = if !s.host_has_usage() {
        col()
            .w_full()
            .px(24.0)
            .py(32.0)
            .gap(8.0)
            .child(t.strong("Host update required"))
            .child(t.small("Deep token usage analytics requires host protocol 31 or newer."))
    } else if let Some(ref u) = s.usage {
        match s.usage_subtab {
            UsageSubTab::Overview => col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(overview_tab(s, u, t, w)),
            UsageSubTab::McpTools => col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(mcp_tab(s, u, t, w)),
            UsageSubTab::SkillsContext => col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(skills_tab(s, u, t, w)),
            UsageSubTab::Sessions => sessions_tab(s, u, t, w),
        }
    } else if let Some(ref err) = s.usage_error {
        col()
            .key("usage-error")
            .w_full()
            .px(24.0)
            .py(32.0)
            .gap(10.0)
            .child(t.strong("Could not load usage analytics"))
            .child(t.small(err.clone()).color(status_danger_text(t)).wrap_anywhere())
            .child(row().child(t.button("Try Again", Btn::Default, None, |s| s.refresh_usage())))
    } else {
        row()
            .key("usage-loading")
            .w_full()
            .px(24.0)
            .py(32.0)
            .gap(8.0)
            .center_y()
            .child(
                icon(&ic::SPINNER, 14.0)
                    .color(t.text2)
                    .looping(rune::LoopSpec::rotation(0.9)),
            )
            .child(t.small("Analyzing tokens, MCP schemas, and native transcripts…"))
    };

    let mut root = col()
        .key("settings")
        .grow(1.0)
        .min_w(540.0)
        .h_full()
        .min_h(0.0)
        .fill(t.content)
        .child(bar)
        .child(subtabs)
        .child(body);
    if !mac {
        root = root.border_sides([0.0, 0.0, 0.0, 1.0], Color::BLACK.alpha(0.35));
    }
    root
}

fn range_segmented(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let mut seg = row()
        .key("usage-range")
        .padding(2.0)
        .gap(2.0)
        .radius(t.btn_radius + 1.0)
        .fill(Color::WHITE.alpha(0.06));
    for (r, label) in [
        (Range::Today, "Today"),
        (Range::Week, "7d"),
        (Range::Month, "30d"),
        (Range::All, "All"),
    ] {
        let on = s.usage_range == r;
        let mut item = row()
            .key(format!("usage-range-{}", label.to_lowercase()))
            .px(8.0)
            .h(if mac { 20.0 } else { 26.0 })
            .center_y()
            .radius(t.btn_radius)
            .role("button")
            .label(label)
            .focusable(true)
            .on_press(move |s: &mut App| s.set_usage_range(r))
            .child(
                text(label)
                    .font(TextStyle::new(if mac { 11.5 } else { 12.5 }, if on { MEDIUM } else { 400.0 }))
                    .color(if on { t.text } else { t.text2 }),
            );
        item = if on {
            item.fill(t.control)
        } else {
            item.hover(Color::WHITE.alpha(0.05))
        };
        seg = seg.child(item);
    }
    seg
}

// ---------------------------------------------------------------------------
// Sub-tab 1: Overview & Models
// ---------------------------------------------------------------------------

fn overview_tab(s: &App, u: &UsageReport, t: &Theme, pane_w: f32) -> El {
    let pad = if t.mac() { 20.0 } else { 24.0 };
    let two_col = pane_w >= 860.0;

    // 4 KPI Hero Tiles
    let kpis = row()
        .key("usage-kpis")
        .w_full()
        .gap(12.0)
        .flex_wrap()
        .child(kpi_total_tokens(u, t))
        .child(kpi_cache_hit(u, t))
        .child(kpi_spend(u, t))
        .child(kpi_waste(u, t));

    // Mid row: 14-day Daily Token Activity + Startup Context Tax
    let daily = daily_chart_card(u, t);
    let startup = startup_tax_card(u, t);
    let mid = if two_col {
        row()
            .w_full()
            .gap(12.0)
            .child(daily.grow(1.45).min_w(340.0))
            .child(startup.grow(1.0).min_w(280.0))
    } else {
        col().w_full().gap(12.0).child(daily).child(startup)
    };

    // By Model & Agent expandable table
    let models = models_table_card(s, u, t);

    col()
        .key("usage-overview")
        .w_full()
        .px(pad)
        .py(18.0)
        .gap(14.0)
        .child(kpis)
        .child(mid)
        .child(models)
}

fn kpi_shell(t: &Theme, key: &str, label: &str) -> El {
    usage_card(t)
        .key(key.to_string())
        .grow(1.0)
        .min_w(205.0)
        .w(215.0)
        .padding(14.0)
        .gap(10.0)
        .justify_between()
        .child(
            text(label.to_string())
                .font(TextStyle::new(11.5, MEDIUM))
                .color(t.text2),
        )
}

fn kpi_total_tokens(u: &UsageReport, t: &Theme) -> El {
    let total = u.tokens.total();
    let delta = u.prior_total_tokens.and_then(|prior| {
        if prior == 0 {
            return None;
        }
        let pct = ((total as f64 - prior as f64) * 100.0 / prior as f64).round() as i64;
        let sign = if pct >= 0 { "+" } else { "" };
        Some(pill(
            format!("{sign}{pct}%"),
            t.text2,
            Color::WHITE.alpha(0.08),
        ))
    });
    let mut hero = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(compact_tokens(total))
                .font(TextStyle::new(24.0, 600.0).lh(26.0))
                .color(t.text),
        );
    if let Some(d) = delta {
        hero = hero.child(d);
    }
    let bar = segmented_bar(
        &[
            (u.tokens.cache_read, step_1()),
            (u.tokens.cache_write, step_2()),
            (u.tokens.fresh_input, step_3()),
            (u.tokens.output, step_4()),
            (u.tokens.thought, step_5()),
        ],
        5.0,
    );
    let legend = row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .child(dot_legend(t, step_1(), format!("{} read", compact_tokens(u.tokens.cache_read))))
        .child(dot_legend(t, step_2(), format!("{} wr", compact_tokens(u.tokens.cache_write))))
        .child(dot_legend(t, step_3(), format!("{} in", compact_tokens(u.tokens.fresh_input))))
        .child(dot_legend(t, step_4(), format!("{} out", compact_tokens(u.tokens.output))))
        .child(dot_legend(t, step_5(), format!("{} thk", compact_tokens(u.tokens.thought))));

    kpi_shell(t, "usage-kpi-tokens", "Total Tokens")
        .child(hero)
        .child(col().w_full().gap(6.0).child(bar).child(legend))
        .child(t.faint(format!("{} sessions · {} turns", u.sessions, u.turns)))
}

fn kpi_cache_hit(u: &UsageReport, t: &Theme) -> El {
    let pct_str = u
        .tokens
        .cache_hit_pct()
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "–".into());
    let mut hero = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(pct_str)
                .font(TextStyle::new(24.0, 600.0).lh(26.0))
                .color(t.text),
        );
    if u.cache_busts > 0 {
        hero = hero.child(pill_dot(
            format!("{} busts", u.cache_busts),
            status_danger_text(t),
            pill_bg(),
            status_danger_bar(t),
        ));
    }
    let warm = u
        .warm_cache_hit_pct
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "–".into());
    let cold = u
        .cold_cache_hit_pct
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "–".into());
    let ttl_note = if u.tokens.cache_write_5m > 0 || u.tokens.cache_write_1h > 0 {
        format!(
            "Writes: {} (5m) · {} (1h)",
            compact_tokens(u.tokens.cache_write_5m),
            compact_tokens(u.tokens.cache_write_1h)
        )
    } else {
        format!("Cache writes: {}", compact_tokens(u.tokens.cache_write))
    };

    kpi_shell(t, "usage-kpi-cache", "Prompt Cache Hit")
        .child(hero)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(t.small(format!("Warm (T2+): {warm}")).color(t.text))
                .child(t.small(format!("Cold (T1): {cold}"))),
        )
        .child(t.faint(ttl_note))
}

fn kpi_spend(u: &UsageReport, t: &Theme) -> El {
    let billed_hero = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(fmt_usd(u.billed_usd))
                .font(TextStyle::new(24.0, 600.0).lh(26.0))
                .color(t.text),
        )
        .child(pill(
            if u.billed_usd > 0.0 { "Billed API" } else { "No API spend" },
            pill_fg(),
            pill_bg(),
        ));

    let billed_sub = if u.billed_sources.is_empty() {
        "Gateway & API-key calls appear here".to_string()
    } else {
        format!(
            "{} · saved {} via cache",
            u.billed_sources.join(", "),
            fmt_usd(u.billed_cache_saved_usd)
        )
    };

    let sub_strip = col()
        .w_full()
        .pt(8.0)
        .gap(3.0)
        .border_sides([0.5, 0.0, 0.0, 0.0], t.sep)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(t.faint("Subscription plans (API equiv.)"))
                .child(
                    text(format!("~{}", fmt_usd(u.sub_equiv_usd)))
                        .font(TextStyle::new(12.5, MEDIUM))
                        .color(t.text2),
                ),
        )
        .child(t.faint(format!(
            "Included in plan · saved ~{} via cache",
            fmt_usd(u.sub_cache_saved_usd)
        )));

    kpi_shell(t, "usage-kpi-spend", "API / Gateway Spend")
        .child(billed_hero)
        .child(t.small(billed_sub))
        .child(sub_strip)
}

fn kpi_waste(u: &UsageReport, t: &Theme) -> El {
    let hero = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(compact_tokens(u.wasted_tokens))
                .font(TextStyle::new(24.0, 600.0).lh(26.0))
                .color(t.text),
        );
    let details = col()
        .w_full()
        .gap(3.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .child(t.small(format!("Rewound ({} edits)", u.rewound_count)))
                .child(t.mono_small(compact_tokens(u.rewound_tokens))),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(t.small("Cancelled / errored"))
                .child(t.mono_small(compact_tokens(u.cancelled_error_tokens))),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(t.small("Side (/btw) & background"))
                .child(t.mono_small(compact_tokens(u.background_tokens))),
        );

    kpi_shell(t, "usage-kpi-waste", "Wasted & Background")
        .child(hero)
        .child(details)
}

fn daily_chart_card(u: &UsageReport, t: &Theme) -> El {
    let max_day = u
        .daily
        .iter()
        .map(|d| d.tokens.total())
        .max()
        .unwrap_or(0)
        .max(1);
    let now_off = utc_offset_ms(u.until);

    let mut bars = row()
        .w_full()
        .h(120.0)
        .gap(4.0)
        .items_end()
        .pt(8.0);
    for (idx, d) in u.daily.iter().enumerate() {
        let tot = d.tokens.total();
        let h_tot = if tot == 0 {
            2.0
        } else {
            ((tot as f64 / max_day as f64) * 102.0).max(4.0) as f32
        };
        let seg_h = |n: u64| -> f32 {
            if tot == 0 || n == 0 {
                0.0
            } else {
                ((n as f64 / tot as f64) * h_tot as f64).max(1.5) as f32
            }
        };
        let tip = format!(
            "{}: {} total ({} cached, {} write, {} fresh, {} out)",
            day_label(d.day_start_ms, now_off),
            compact_tokens(tot),
            compact_tokens(d.tokens.cache_read),
            compact_tokens(d.tokens.cache_write),
            compact_tokens(d.tokens.fresh_input),
            compact_tokens(d.tokens.total_output())
        );
        let mut stack = col()
            .w_full()
            .h(h_tot)
            .radius(2.5)
            .clip_rounded(2.5)
            .justify_end()
            .help(tip);
        if tot == 0 {
            stack = stack.fill(Color::WHITE.alpha(0.06));
        } else {
            for (n, color) in [
                (d.tokens.thought, step_5()),
                (d.tokens.output, step_4()),
                (d.tokens.fresh_input, step_3()),
                (d.tokens.cache_write, step_2()),
                (d.tokens.cache_read, step_1()),
            ] {
                let sh = seg_h(n);
                if sh > 0.0 {
                    stack = stack.child(el().w_full().h(sh).fill(color));
                }
            }
        }
        let show_lbl = idx == 0 || idx + 1 == u.daily.len() || idx == u.daily.len() / 2;
        let lbl = if show_lbl {
            day_label(d.day_start_ms, now_off)
        } else {
            String::new()
        };
        bars = bars.child(
            col()
                .grow(1.0)
                .min_w(8.0)
                .gap(4.0)
                .items_center()
                .justify_end()
                .child(stack)
                .child(
                    text(lbl)
                        .font(TextStyle::new(9.5, 400.0))
                        .color(t.text3)
                        .truncate(),
                ),
        );
    }

    usage_card(t)
        .key("usage-daily-chart")
        .padding(14.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(t.strong("Daily Token Activity"))
                .child(t.faint(format!("Peak {}/day", compact_tokens(max_day)))),
        )
        .child(bars)
}

fn startup_tax_card(u: &UsageReport, t: &Theme) -> El {
    let st = &u.startup_summary;
    let total_raw = st.mcp_raw_tokens
        + st.builtins_tokens
        + st.skills_catalog_tokens
        + st.memory_tokens
        + st.repo_instructions_tokens;

    let bar = segmented_bar(
        &[
            (st.mcp_raw_tokens, step_1()),
            (st.builtins_tokens, step_2()),
            (st.skills_catalog_tokens, step_3()),
            (st.memory_tokens, step_4()),
            (st.repo_instructions_tokens, step_5()),
        ],
        7.0,
    );

    let line = |color: Color, name: &str, val: u64| {
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(dot_legend(t, color, name))
            .child(t.mono_small(format!("~{}", compact_tokens(val))))
    };

    usage_card(t)
        .key("usage-startup-tax")
        .padding(14.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(t.strong("Startup Context Tax"))
                .child(
                    t.small_button("Inspect MCP →", |s: &mut App| {
                        s.usage_subtab = UsageSubTab::McpTools;
                    })
                    .key("usage-inspect-mcp"),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(t.faint("Claude (native deferred)"))
                        .child(
                            text(format!("~{} / turn", compact_tokens(st.claude_effective_tokens)))
                                .font(TextStyle::new(14.0, 600.0))
                                .color(t.text),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(t.faint("Eager harnesses"))
                        .child(
                            text(format!("~{} / turn", compact_tokens(st.eager_effective_tokens)))
                                .font(TextStyle::new(14.0, 600.0))
                                .color(if st.eager_effective_tokens > 8_000 {
                                    status_warn_text(t)
                                } else {
                                    t.text
                                }),
                        ),
                ),
        )
        .child(bar)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(line(step_1(), "MCP schemas (raw)", st.mcp_raw_tokens))
                .child(line(
                    step_2(),
                    &format!("AgentOS built-ins ({})", st.builtins_count),
                    st.builtins_tokens,
                ))
                .child(line(step_3(), "Skills catalog", st.skills_catalog_tokens))
                .child(line(step_4(), "Workspace memory", st.memory_tokens))
                .child(line(step_5(), "Repo instructions", st.repo_instructions_tokens)),
        )
        .child(t.faint(format!("Raw startup total: ~{} tokens", compact_tokens(total_raw))))
}

fn models_table_card(s: &App, u: &UsageReport, t: &Theme) -> El {
    let mut table = usage_card(t).key("usage-models-table").w_full();
    table = table.child(
        row()
            .w_full()
            .px(14.0)
            .py(10.0)
            .justify_between()
            .center_y()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
            .child(t.strong("By Model & Agent"))
            .child(t.faint("Click a row for model-native extras")),
    );

    if u.models.is_empty() {
        return table.child(
            row()
                .w_full()
                .padding(16.0)
                .child(t.small("No model usage recorded in this period yet.")),
        );
    }

    // Header row
    table = table.child(
        row()
            .w_full()
            .px(14.0)
            .py(6.0)
            .gap(8.0)
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
            .child(t.faint("Model & Harness").grow(1.8).min_w(160.0))
            .child(t.faint("Source / Billing").w(150.0))
            .child(t.faint("Turns").w(56.0))
            .child(t.faint("Tokens").w(130.0))
            .child(t.faint("Cache").w(60.0))
            .child(t.faint("Cost / Equiv").w(110.0)),
    );

    for (i, m) in u.models.iter().enumerate() {
        let row_id = format!("{}|{}|{:?}", m.model_id, m.agent.as_str(), m.profile_name);
        let expanded = s.usage_expanded_model.as_deref() == Some(row_id.as_str());
        let rid_click = row_id.clone();

        let sub_label = match &m.profile_name {
            Some(p) => format!("{} · {}", m.agent.display_name(), p),
            None => m.agent.display_name().to_string(),
        };
        let cache_pct = m
            .tokens
            .cache_hit_pct()
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "–".into());
        let cost_str = match m.billing {
            BillingKind::SubEquiv => format!("~{}", fmt_usd(m.cost_usd)),
            BillingKind::ApiExact | BillingKind::ApiCalc => fmt_usd(m.cost_usd),
        };

        let mut r = row()
            .key(format!("usage-model-{i}"))
            .w_full()
            .px(14.0)
            .py(9.0)
            .gap(8.0)
            .center_y()
            .role("button")
            .label(format!("Inspect {}", m.model_id))
            .focusable(true)
            .hover(Color::WHITE.alpha(0.04))
            .on_press(move |s: &mut App| {
                if s.usage_expanded_model.as_deref() == Some(rid_click.as_str()) {
                    s.usage_expanded_model = None;
                } else {
                    s.usage_expanded_model = Some(rid_click.clone());
                }
            })
            .child(
                row()
                    .grow(1.8)
                    .min_w(160.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        icon(
                            if expanded { &ic::CHEVRON_D } else { &ic::CHEVRON_R },
                            10.0,
                        )
                        .color(t.text3),
                    )
                    .child(
                        col()
                            .min_w(0.0)
                            .gap(1.0)
                            .child(t.strong(m.model_id.clone()).truncate())
                            .child(t.faint(sub_label).truncate()),
                    ),
            )
            .child(
                row()
                    .w(150.0)
                    .gap(4.0)
                    .center_y()
                    .flex_wrap()
                    .child(pill(source_label(m.source), t.text2, Color::WHITE.alpha(0.07)))
                    .child(billing_pill(t, m.billing)),
            )
            .child(t.mono_small(format!("{}", m.turns)).w(56.0))
            .child(
                col()
                    .w(130.0)
                    .gap(1.0)
                    .child(t.mono_small(compact_tokens(m.tokens.total())).color(t.text))
                    .child(t.faint(format!(
                        "{} out · {} thk",
                        compact_tokens(m.tokens.output),
                        compact_tokens(m.tokens.thought)
                    ))),
            )
            .child(
                text(cache_pct)
                    .font(TextStyle::new(12.0, MEDIUM))
                    .color(t.text)
                    .w(60.0),
            )
            .child(
                col()
                    .w(110.0)
                    .gap(1.0)
                    .child(t.mono_small(cost_str).color(t.text))
                    .child(t.faint(format!("saved {}", fmt_usd(m.cache_saved_usd)))),
            );
        if i % 2 == 1 {
            r = r.fill(Color::WHITE.alpha(0.02));
        }
        table = table.child(r);

        if expanded {
            let ex = &m.extras;
            let mut chips = row().w_full().gap(10.0).flex_wrap().center_y();
            chips = chips.child(t.small(format!("API calls: {}", ex.api_calls)));
            chips = chips.child(t.small(format!(
                "Fresh: {} · Cache read: {} · Write: {}",
                compact_tokens(m.tokens.fresh_input),
                compact_tokens(m.tokens.cache_read),
                compact_tokens(m.tokens.cache_write)
            )));
            if m.tokens.cache_write_5m > 0 || m.tokens.cache_write_1h > 0 {
                chips = chips.child(t.small(format!(
                    "TTL 5m/1h: {} / {}",
                    compact_tokens(m.tokens.cache_write_5m),
                    compact_tokens(m.tokens.cache_write_1h)
                )));
            }
            if ex.peak_context_tokens > 0 {
                let win = ex
                    .context_window_size
                    .map(|w| format!(" / {}", compact_tokens(w)))
                    .unwrap_or_default();
                chips = chips.child(t.small(format!(
                    "Peak ctx: {}{}",
                    compact_tokens(ex.peak_context_tokens),
                    win
                )));
            }
            if ex.compactions > 0 {
                chips = chips.child(pill(
                    format!("{} compactions", ex.compactions),
                    status_warn_text(t),
                    pill_bg(),
                ));
            }
            if ex.subagent_runs > 0 {
                chips = chips.child(t.small(format!(
                    "Subagents: {} ({} tok)",
                    ex.subagent_runs,
                    compact_tokens(ex.subagent_tokens)
                )));
            }
            if let Some(active) = ex.native_tool_search_active {
                chips = chips.child(pill(
                    if active {
                        "Native Tool Search: Active"
                    } else {
                        "Native Tool Search: Idle"
                    },
                    pill_fg(),
                    pill_bg(),
                ));
            }
            if let Some(ttft) = m.avg_ttft_ms {
                chips = chips.child(t.small(format!("Avg TTFT: {}ms", ttft)));
            }
            if let Some(tps) = m.avg_tok_per_sec {
                chips = chips.child(t.small(format!("Speed: {:.1} tok/s", tps)));
            }
            if let Some(ref ef) = ex.effort {
                chips = chips.child(t.small(format!("Effort: {ef}")));
            }
            table = table.child(
                col()
                    .w_full()
                    .px(32.0)
                    .py(10.0)
                    .fill(Color::WHITE.alpha(0.03))
                    .border_sides([0.5, 0.0, 0.5, 0.0], t.sep)
                    .child(chips),
            );
        }
    }

    table
}

// ---------------------------------------------------------------------------
// Sub-tab 2: MCP & Tools
// ---------------------------------------------------------------------------

fn mcp_tab(s: &App, u: &UsageReport, t: &Theme, _pane_w: f32) -> El {
    let pad = if t.mac() { 20.0 } else { 24.0 };
    let mut root = col().key("usage-mcp").w_full().px(pad).py(18.0).gap(14.0);

    // Harness-aware bloat alert banner
    if !u.mcp_alerts.is_empty() {
        let first = &u.mcp_alerts[0];
        let mut banner = row()
            .key("usage-mcp-alert-banner")
            .w_full()
            .padding(14.0)
            .gap(12.0)
            .center_y()
            .radius(t.box_radius)
            .fill(status_warn_bar(t).alpha(0.06))
            .border(0.5, status_warn_bar(t).alpha(0.28))
            .child(icon(&ic::WARN, 16.0).color(status_warn_text(t)))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        t.strong(format!(
                            "{} MCP schema alert{}",
                            u.mcp_alerts.len(),
                            if u.mcp_alerts.len() == 1 { "" } else { "s" }
                        ))
                        .color(status_warn_text(t)),
                    )
                    .child(t.small(first.summary.clone()).wrap_anywhere()),
            );
        if s.admin && !u.deferral_policy.defer_eager_harnesses {
            let mut next_pol = u.deferral_policy.clone();
            next_pol.defer_eager_harnesses = true;
            banner = banner.child(
                t.button("Auto-Defer Eager Harnesses", Btn::Default, None, move |s| {
                    s.set_deferral_policy(next_pol.clone());
                })
                .key("usage-auto-defer"),
            );
        }
        root = root.child(banner);
    }

    // 3 Summary Cards
    let total_raw_mcp: u64 = u
        .mcp_servers
        .iter()
        .filter(|m| !m.is_builtin && m.enabled)
        .map(|m| m.raw_schema_tokens)
        .sum();
    let total_eager_mcp: u64 = u
        .mcp_servers
        .iter()
        .filter(|m| !m.is_builtin)
        .map(|m| m.effective_eager_tokens)
        .sum();

    let summary_row = row()
        .w_full()
        .gap(12.0)
        .flex_wrap()
        .child(
            usage_card(t)
                .grow(1.0)
                .min_w(210.0)
                .padding(14.0)
                .gap(6.0)
                .child(t.faint("MCP Schema Overhead"))
                .child(
                    text(format!("~{} raw", compact_tokens(total_raw_mcp)))
                        .font(TextStyle::new(20.0, 600.0))
                        .color(t.text),
                )
                .child(t.small(format!(
                    "Effective eager load: {} tok",
                    compact_tokens(total_eager_mcp)
                ))),
        )
        .child(
            usage_card(t)
                .grow(1.0)
                .min_w(210.0)
                .padding(14.0)
                .gap(6.0)
                .child(t.faint("MCP Calls & Health"))
                .child(
                    text(format!("{} calls", u.mcp_total_calls))
                        .font(TextStyle::new(20.0, 600.0))
                        .color(t.text),
                )
                .child(t.small(format!(
                    "{} ok · {} err · {} denied · p50 {}",
                    u.mcp_ok_calls,
                    u.mcp_errors,
                    u.mcp_denials,
                    u.mcp_p50_latency_ms
                        .map(fmt_ms)
                        .unwrap_or_else(|| "–".into())
                ))),
        )
        .child(
            usage_card(t)
                .grow(1.0)
                .min_w(210.0)
                .padding(14.0)
                .gap(6.0)
                .child(t.faint("Runtime Tool Payloads"))
                .child(
                    text(compact_tokens(
                        u.mcp_runtime_payload_tokens + u.sandbox_runtime_payload_tokens,
                    ))
                    .font(TextStyle::new(20.0, 600.0))
                    .color(t.text),
                )
                .child(t.small(format!(
                    "MCP {} · Sandbox {} · {} truncated",
                    compact_tokens(u.mcp_runtime_payload_tokens),
                    compact_tokens(u.sandbox_runtime_payload_tokens),
                    u.mcp_truncated
                ))),
        );
    root = root.child(summary_row);

    // Toggleable MCP Servers vs Sandbox Tools Table
    let toggle = row()
        .padding(2.0)
        .gap(2.0)
        .radius(t.btn_radius + 1.0)
        .fill(Color::WHITE.alpha(0.06))
        .child(
            row()
                .key("usage-mcp-view-servers")
                .px(9.0)
                .py(4.0)
                .radius(t.btn_radius)
                .role("button")
                .label("MCP Servers")
                .focusable(true)
                .fill(if !s.usage_mcp_view_sandbox {
                    t.control
                } else {
                    Color::TRANSPARENT
                })
                .on_press(|s: &mut App| s.usage_mcp_view_sandbox = false)
                .child(t.small("MCP Servers").color(if !s.usage_mcp_view_sandbox {
                    t.text
                } else {
                    t.text2
                })),
        )
        .child(
            row()
                .key("usage-mcp-view-sandbox")
                .px(9.0)
                .py(4.0)
                .radius(t.btn_radius)
                .role("button")
                .label("Sandbox Tools")
                .focusable(true)
                .fill(if s.usage_mcp_view_sandbox {
                    t.control
                } else {
                    Color::TRANSPARENT
                })
                .on_press(|s: &mut App| s.usage_mcp_view_sandbox = true)
                .child(t.small("Sandbox Tools").color(if s.usage_mcp_view_sandbox {
                    t.text
                } else {
                    t.text2
                })),
        );

    let mut table = usage_card(t).key("usage-mcp-table").w_full().child(
        row()
            .w_full()
            .px(14.0)
            .py(10.0)
            .justify_between()
            .center_y()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
            .child(t.strong(if s.usage_mcp_view_sandbox {
                "Sandbox Tools (Bash, Read, Edit, Search…)"
            } else {
                "MCP Servers & Built-ins"
            }))
            .child(toggle),
    );

    if s.usage_mcp_view_sandbox {
        if u.sandbox_tools.is_empty() {
            table = table.child(
                row()
                    .w_full()
                    .padding(16.0)
                    .child(t.small("No sandbox tool calls recorded in this period.")),
            );
        } else {
            table = table.child(
                row()
                    .w_full()
                    .px(14.0)
                    .py(6.0)
                    .gap(8.0)
                    .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                    .child(t.faint("Tool").grow(1.0))
                    .child(t.faint("Calls").w(70.0))
                    .child(t.faint("Payload").w(100.0))
                    .child(t.faint("Avg/call").w(90.0))
                    .child(t.faint("p50").w(70.0))
                    .child(t.faint("Errors").w(60.0)),
            );
            for (i, tr) in u.sandbox_tools.iter().enumerate() {
                let mut r = row()
                    .w_full()
                    .px(14.0)
                    .py(8.0)
                    .gap(8.0)
                    .center_y()
                    .child(t.mono_small(tr.name.clone()).color(t.text).grow(1.0).truncate())
                    .child(t.mono_small(tr.calls.to_string()).w(70.0))
                    .child(t.mono_small(compact_tokens(tr.payload_tokens)).w(100.0))
                    .child(t.mono_small(compact_tokens(tr.avg_payload_tokens)).w(90.0))
                    .child(
                        t.mono_small(tr.p50_latency_ms.map(fmt_ms).unwrap_or_else(|| "–".into()))
                            .w(70.0),
                    )
                    .child(t.mono_small(tr.errors.to_string()).w(60.0));
                if i % 2 == 1 {
                    r = r.fill(Color::WHITE.alpha(0.02));
                }
                table = table.child(r);
            }
        }
    } else {
        table = table.child(
            row()
                .w_full()
                .px(14.0)
                .py(6.0)
                .gap(8.0)
                .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                .child(t.faint("Server").grow(1.5).min_w(160.0))
                .child(t.faint("Raw Schema").w(110.0))
                .child(t.faint("Effective Load").w(125.0))
                .child(t.faint("Runtime").w(85.0))
                .child(t.faint("Calls").w(64.0))
                .child(t.faint("Delivery").w(125.0)),
        );
        for (i, srv) in u.mcp_servers.iter().enumerate() {
            let expanded = s.usage_expanded_mcp.as_deref() == Some(srv.connector_id.as_str());
            let cid = srv.connector_id.clone();
            let cid_click = cid.clone();
            let heavy = !srv.is_builtin && srv.raw_schema_tokens >= 2_500;

            let delivery_el = if srv.is_builtin {
                pill("Built-in", t.text2, Color::WHITE.alpha(0.07))
            } else if s.admin {
                let cid_d = cid.clone();
                let cur = srv.delivery_mode;
                popup_button(t, format!("usage-deliv-{cid}"), delivery_label(cur))
                    .on_press(move |_s: &mut App, tx: &mut Tx| {
                        let mut menu = rune::PopupMenu::new();
                        for m in [
                            McpDeliveryMode::Auto,
                            McpDeliveryMode::ForceLazy,
                            McpDeliveryMode::AlwaysEager,
                        ] {
                            menu = menu.item(
                                rune::PopupItem::new(m.as_str(), delivery_label(m))
                                    .checked(m == cur),
                            );
                        }
                        let cid2 = cid_d.clone();
                        tx.popup_menu(menu, format!("usage-deliv-{cid_d}"), move |s: &mut App, picked, _| {
                            if let Some(mode) = picked.and_then(McpDeliveryMode::parse) {
                                s.set_connector_delivery(&cid2, mode);
                            }
                        });
                    })
            } else {
                pill(delivery_label(srv.delivery_mode), t.text2, Color::WHITE.alpha(0.07))
            };

            let mut r = row()
                .key(format!("usage-mcp-row-{cid}"))
                .w_full()
                .px(14.0)
                .py(9.0)
                .gap(8.0)
                .center_y()
                .role("button")
                .label(format!("Inspect {}", srv.name))
                .focusable(true)
                .hover(Color::WHITE.alpha(0.04))
                .on_press(move |s: &mut App| {
                    if s.usage_expanded_mcp.as_deref() == Some(cid_click.as_str()) {
                        s.usage_expanded_mcp = None;
                    } else {
                        s.usage_expanded_mcp = Some(cid_click.clone());
                    }
                })
                .child(
                    row()
                        .grow(1.5)
                        .min_w(160.0)
                        .gap(8.0)
                        .center_y()
                        .child(
                            icon(
                                if expanded { &ic::CHEVRON_D } else { &ic::CHEVRON_R },
                                10.0,
                            )
                            .color(t.text3),
                        )
                        .child(
                            col()
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    row()
                                        .gap(6.0)
                                        .center_y()
                                        .child(t.strong(srv.name.clone()).truncate())
                                        .children(if !srv.enabled {
                                            Some(pill("Off", t.text3, Color::WHITE.alpha(0.06)))
                                        } else {
                                            None
                                        }),
                                )
                                .child(t.faint(format!(
                                    "{}/{} tools · {} ws",
                                    srv.tools_enabled, srv.tools_total, srv.workspace_count
                                ))),
                        ),
                )
                .child(
                    col()
                        .w(110.0)
                        .gap(1.0)
                        .child(
                            t.mono_small(format!("~{}", compact_tokens(srv.raw_schema_tokens)))
                                .color(if heavy { status_warn_text(t) } else { t.text }),
                        )
                        .child(t.faint(fmt_bytes(srv.raw_schema_bytes))),
                )
                .child(
                    col()
                        .w(125.0)
                        .gap(1.0)
                        .child(
                            t.mono_small(compact_tokens(srv.effective_eager_tokens))
                                .color(t.text),
                        )
                        .child(t.faint(if srv.eager_turns > 0 {
                            format!("{} eager turns", srv.eager_turns)
                        } else if srv.claude_native_deferred {
                            "Deferred".into()
                        } else {
                            "0 turns".into()
                        })),
                )
                .child(t.mono_small(compact_tokens(srv.runtime_payload_tokens)).w(85.0))
                .child(t.mono_small(srv.calls.to_string()).w(64.0))
                .child(row().w(125.0).child(delivery_el));
            if i % 2 == 1 {
                r = r.fill(Color::WHITE.alpha(0.02));
            }
            table = table.child(r);

            if expanded {
                let mut detail = col()
                    .w_full()
                    .px(30.0)
                    .py(10.0)
                    .gap(8.0)
                    .fill(Color::WHITE.alpha(0.03))
                    .border_sides([0.5, 0.0, 0.5, 0.0], t.sep);

                // Per-harness delivery badges + jump to Connectors
                let mut harness_bar = row().w_full().gap(6.0).flex_wrap().center_y();
                for hs in &srv.per_harness {
                    let (fg, bg) = if hs.eager {
                        (status_warn_text(t), pill_bg())
                    } else {
                        (pill_fg(), pill_bg())
                    };
                    harness_bar = harness_bar.child(pill(
                        format!("{}: {}", hs.agent.display_name(), hs.status),
                        fg,
                        bg,
                    ));
                }
                if !srv.is_builtin {
                    let cid_jump = srv.connector_id.clone();
                    harness_bar = harness_bar.child(el().grow(1.0)).child(
                        t.small_button("Open in Connectors →", move |s: &mut App| {
                            s.sel_conn = Some(cid_jump.clone());
                            s.conn_builtins = false;
                            s.open_settings(Tab::Connectors);
                        }),
                    );
                }
                detail = detail.child(harness_bar);

                // Top tools for this server (sorted by schema tokens)
                for tool in srv.tools.iter().take(12) {
                    detail = detail.child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(t.mono_small(tool.name.clone()).color(t.text).grow(1.0).truncate())
                            .child(t.faint(format!("~{} tok", compact_tokens(tool.raw_schema_tokens))).w(85.0))
                            .child(t.faint(format!("{} calls", tool.calls)).w(70.0))
                            .child(t.faint(format!("{} payload", compact_tokens(tool.payload_tokens))).w(95.0))
                            .child(
                                t.faint(tool.p50_latency_ms.map(fmt_ms).unwrap_or_else(|| "–".into()))
                                    .w(60.0),
                            ),
                    );
                }
                if srv.tools.len() > 12 {
                    detail = detail.child(t.faint(format!("…and {} more tools", srv.tools.len() - 12)));
                }
                table = table.child(detail);
            }
        }
    }
    root = root.child(table);

    // Heaviest tool responses
    if !u.heaviest_tools.is_empty() {
        let mut heavy = usage_card(t).key("usage-heaviest-tools").w_full().child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .justify_between()
                .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                .child(t.strong("Heaviest Tool Responses"))
                .child(t.faint("Largest runtime token payloads")),
        );
        for tr in u.heaviest_tools.iter().take(8) {
            heavy = heavy.child(
                row()
                    .w_full()
                    .px(14.0)
                    .py(7.0)
                    .gap(8.0)
                    .center_y()
                    .child(t.mono_small(tr.name.clone()).color(t.text).grow(1.0).truncate())
                    .child(
                        t.faint(tr.connector_name.as_deref().unwrap_or("Sandbox"))
                            .w(120.0)
                            .truncate(),
                    )
                    .child(t.mono_small(format!("{} tok", compact_tokens(tr.payload_tokens))).w(95.0))
                    .child(t.faint(format!("{} calls", tr.calls)).w(70.0)),
            );
        }
        root = root.child(heavy);
    }

    // Harness-Aware MCP Deferral Policy Card (Admin-gated)
    root = root.child(deferral_policy_card(s, &u.deferral_policy, t));

    root
}

fn deferral_policy_card(s: &App, pol: &McpDeferralPolicy, t: &Theme) -> El {
    let claude_label = match pol.claude_tool_search_pct {
        0 => "Default (~10%)".to_string(),
        100 => "Always on (true)".to_string(),
        n => format!("auto:{n}%"),
    };
    let claude_ctrl = if s.admin {
        let cur = pol.clone();
        popup_button(t, "usage-policy-claude".into(), &claude_label).on_press(
            move |_s: &mut App, tx: &mut Tx| {
                let choices = [(0u32, "Default (~10%)"), (5, "auto:5%"), (10, "auto:10%"), (20, "auto:20%"), (100, "Always on (true)")];
                let mut menu = rune::PopupMenu::new();
                for (v, lbl) in choices {
                    menu = menu.item(
                        rune::PopupItem::new(v.to_string(), lbl)
                            .checked(cur.claude_tool_search_pct == v),
                    );
                }
                let base = cur.clone();
                tx.popup_menu(menu, String::from("usage-policy-claude"), move |s: &mut App, picked, _| {
                    if let Some(v) = picked.and_then(|x| x.parse::<u32>().ok()) {
                        let mut next = base.clone();
                        next.claude_tool_search_pct = v;
                        s.set_deferral_policy(next);
                    }
                });
            },
        )
    } else {
        pill(claude_label, t.text2, Color::WHITE.alpha(0.07))
    };

    let eager_ctrl = if s.admin {
        let mut next = pol.clone();
        next.defer_eager_harnesses = !pol.defer_eager_harnesses;
        t.switch(
            pol.defer_eager_harnesses,
            "Defer eager harnesses",
            move |s: &mut App| s.set_deferral_policy(next.clone()),
        )
        .key("usage-defer-eager-toggle")
    } else {
        pill(
            if pol.defer_eager_harnesses { "On" } else { "Off" },
            t.text2,
            Color::WHITE.alpha(0.07),
        )
    };

    let thresh_label = format!("{} tok / {} total", compact_tokens(pol.eager_tool_threshold_tokens), compact_tokens(pol.eager_total_budget_tokens));
    let thresh_ctrl = if s.admin {
        let cur = pol.clone();
        popup_button(t, "usage-policy-threshold".into(), &thresh_label).on_press(
            move |_s: &mut App, tx: &mut Tx| {
                let presets = [
                    ("1500:4000", "Aggressive (1.5K tool / 4K total)", 1_500u64, 4_000u64),
                    ("2500:8000", "Balanced (2.5K tool / 8K total)", 2_500, 8_000),
                    ("5000:16000", "Relaxed (5K tool / 16K total)", 5_000, 16_000),
                ];
                let mut menu = rune::PopupMenu::new();
                for (id, lbl, tt, tb) in presets {
                    menu = menu.item(
                        rune::PopupItem::new(id, lbl)
                            .checked(cur.eager_tool_threshold_tokens == tt && cur.eager_total_budget_tokens == tb),
                    );
                }
                let base = cur.clone();
                tx.popup_menu(menu, String::from("usage-policy-threshold"), move |s: &mut App, picked, _| {
                    if let Some(id) = picked {
                        if let Some((_, _, tt, tb)) = presets.iter().find(|(k, ..)| *k == id) {
                            let mut next = base.clone();
                            next.eager_tool_threshold_tokens = *tt;
                            next.eager_total_budget_tokens = *tb;
                            s.set_deferral_policy(next);
                        }
                    }
                });
            },
        )
    } else {
        pill(thresh_label, t.text2, Color::WHITE.alpha(0.07))
    };

    let mut card = usage_card(t)
        .key("usage-deferral-policy")
        .w_full()
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .justify_between()
                .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                .child(t.strong("Harness-Aware MCP Deferral"))
                .child(t.faint("Never double-defers native Tool Search")),
        )
        .child(form_row(
            t,
            "Claude Code native Tool Search",
            Some("Passed as ENABLE_TOOL_SEARCH; Auto connectors stay native without double-deferral.".into()),
            claude_ctrl,
        ))
        .child(form_row(
            t,
            "Gateway lazy deferral on eager harnesses",
            Some("Applies agenthost__tool_schema + call_tool to OpenCode, Codex & Cursor (Antigravity always caps at 44 KB).".into()),
            eager_ctrl,
        ))
        .child(form_row(
            t,
            "Eager harness thresholds",
            Some("Tools above the threshold or total budget defer behind gateway lookup.".into()),
            thresh_ctrl,
        ));

    if !s.admin {
        card = card.child(row().px(14.0).pb(10.0).child(local_only(t, "Deferral policy")));
    }
    card
}

// ---------------------------------------------------------------------------
// Sub-tab 3: Skills & Context
// ---------------------------------------------------------------------------

fn skills_tab(_s: &App, u: &UsageReport, t: &Theme, pane_w: f32) -> El {
    let pad = if t.mac() { 20.0 } else { 24.0 };
    let two_col = pane_w >= 820.0;

    // Workspace context budget card
    let mut ws_card = usage_card(t).key("usage-ws-budgets").w_full().child(
        row()
            .w_full()
            .px(14.0)
            .py(10.0)
            .justify_between()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
            .child(t.strong("Before Turn 1 — Context Budget by Workspace"))
            .child(
                row()
                    .gap(10.0)
                    .child(dot_legend(t, step_1(), "MCP"))
                    .child(dot_legend(t, step_2(), "Built-ins"))
                    .child(dot_legend(t, step_3(), "Skills"))
                    .child(dot_legend(t, step_4(), "Memory"))
                    .child(dot_legend(t, step_5(), "Repo")),
            ),
    );
    if u.workspaces.is_empty() {
        ws_card = ws_card.child(row().padding(14.0).child(t.small("No workspaces found.")));
    } else {
        for w in &u.workspaces {
            let tot = w.total_tokens();
            ws_card = ws_card.child(
                col()
                    .w_full()
                    .px(14.0)
                    .py(10.0)
                    .gap(6.0)
                    .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .center_y()
                            .child(
                                row()
                                    .gap(8.0)
                                    .center_y()
                                    .child(t.strong(w.name.clone()))
                                    .child(t.faint(format!("{} sessions", w.sessions))),
                            )
                            .child(
                                t.mono_small(format!("~{} tokens", compact_tokens(tot)))
                                    .color(t.text),
                            ),
                    )
                    .child(segmented_bar(
                        &[
                            (w.mcp_raw_tokens, step_1()),
                            (w.builtins_tokens, step_2()),
                            (w.skills_catalog_tokens, step_3()),
                            (w.memory_tokens, step_4()),
                            (w.repo_instruction_tokens, step_5()),
                        ],
                        7.0,
                    ))
                    .child(t.faint(format!(
                        "MCP ~{} · Built-ins ~{} · Skills ~{} · Memory ~{} · Repo ~{}",
                        compact_tokens(w.mcp_raw_tokens),
                        compact_tokens(w.builtins_tokens),
                        compact_tokens(w.skills_catalog_tokens),
                        compact_tokens(w.memory_tokens),
                        compact_tokens(w.repo_instruction_tokens)
                    ))),
            );
        }
    }

    // Skills table
    let mut sk_card = usage_card(t).key("usage-skills-table").w_full().child(
        row()
            .w_full()
            .px(14.0)
            .py(10.0)
            .justify_between()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
            .child(t.strong("Skills Footprint & Usage"))
            .child(t.faint("Frontmatter catalog vs. full SKILL.md body")),
    );
    if u.skills.is_empty() {
        sk_card = sk_card.child(row().padding(14.0).child(t.small("No approved or project skills enabled.")));
    } else {
        sk_card = sk_card.child(
            row()
                .w_full()
                .px(14.0)
                .py(6.0)
                .gap(8.0)
                .border_sides([0.0, 0.0, 0.5, 0.0], t.sep)
                .child(t.faint("Skill").grow(1.3).min_w(140.0))
                .child(t.faint("Scope").w(120.0))
                .child(t.faint("Catalog/turn").w(90.0))
                .child(t.faint("Body").w(80.0))
                .child(t.faint("Uses").w(75.0))
                .child(t.faint("Loaded").w(85.0)),
        );
        for (i, sk) in u.skills.iter().enumerate() {
            let uses_el = if sk.invocations == 0 {
                pill("Unused", t.text3, mono(0.055))
            } else {
                pill(format!("{}×", sk.invocations), pill_fg(), pill_bg())
            };
            let mut r = row()
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .child(
                    col()
                        .grow(1.3)
                        .min_w(140.0)
                        .child(t.strong(sk.name.clone()).truncate())
                        .child(t.faint(format!("{} files · {}", sk.file_count, fmt_bytes(sk.total_bytes)))),
                )
                .child(t.small(sk.scope.clone()).w(120.0).truncate())
                .child(t.mono_small(format!("~{}", compact_tokens(sk.catalog_tokens))).w(90.0))
                .child(t.mono_small(format!("~{}", compact_tokens(sk.body_tokens))).w(80.0))
                .child(row().w(75.0).child(uses_el))
                .child(t.mono_small(compact_tokens(sk.loaded_tokens)).w(85.0));
            if i % 2 == 1 {
                r = r.fill(Color::WHITE.alpha(0.02));
            }
            sk_card = sk_card.child(r);
        }
    }

    // Bottom 2 cards: Memory overhead + Repo instruction files
    let mut mem_card = usage_card(t).key("usage-memory-card").padding(14.0).gap(8.0).child(
        t.strong("Workspace Memory Overhead"),
    );
    for w in &u.workspaces {
        if w.memory_tokens > 0 || w.memory_reads > 0 {
            mem_card = mem_card.child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        col()
                            .child(t.small(w.name.clone()).color(t.text))
                            .child(t.faint(format!(
                                "{} topics · {} reads ({} tok)",
                                w.memory_topics,
                                w.memory_reads,
                                compact_tokens(w.memory_read_tokens)
                            ))),
                    )
                    .child(t.mono_small(format!("~{} T1", compact_tokens(w.memory_tokens)))),
            );
        }
    }
    if u.workspaces.iter().all(|w| w.memory_tokens == 0 && w.memory_reads == 0) {
        mem_card = mem_card.child(t.small("No workspace memory briefs active."));
    }

    let mut repo_card = usage_card(t).key("usage-repo-files").padding(14.0).gap(8.0).child(
        t.strong("Repo Instruction Files"),
    );
    let mut any_repo = false;
    for w in &u.workspaces {
        if let Some(ref f) = w.repo_instruction_file {
            any_repo = true;
            repo_card = repo_card.child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        col()
                            .child(t.small(w.name.clone()).color(t.text))
                            .child(t.mono_small(f.clone()).color(t.text2)),
                    )
                    .child(t.mono_small(format!(
                        "~{} ({})",
                        compact_tokens(w.repo_instruction_tokens),
                        fmt_bytes(w.repo_instruction_bytes)
                    ))),
            );
        }
    }
    if !any_repo {
        repo_card = repo_card.child(t.small("No CLAUDE.md, AGENTS.md, or .cursorrules detected."));
    }

    let bottom = if two_col {
        row()
            .w_full()
            .gap(12.0)
            .child(mem_card.grow(1.0).min_w(260.0))
            .child(repo_card.grow(1.0).min_w(260.0))
    } else {
        col().w_full().gap(12.0).child(mem_card).child(repo_card)
    };

    col()
        .key("usage-skills")
        .w_full()
        .px(pad)
        .py(18.0)
        .gap(14.0)
        .child(ws_card)
        .child(sk_card)
        .child(bottom)
}

// ---------------------------------------------------------------------------
// Sub-tab 4: Sessions & Technical Forensics (Master-Detail)
// ---------------------------------------------------------------------------

fn sessions_tab(s: &App, u: &UsageReport, t: &Theme, pane_w: f32) -> El {
    let list_w = if pane_w < 820.0 { 250.0 } else { 310.0 };

    // Filter & sort session summaries
    let q = s.usage_session_search.text.trim().to_ascii_lowercase();
    let mut items: Vec<&SessionUsageSummary> = u
        .sessions_list
        .iter()
        .filter(|x| {
            let pass_filter = match s.usage_session_filter {
                SessionUsageFilter::All => true,
                SessionUsageFilter::Automations => x.is_automation,
                SessionUsageFilter::CacheBusts => x.cache_busts > 0,
                SessionUsageFilter::Subagents => x.subagent_count > 0,
            };
            let pass_q = q.is_empty()
                || x.title.to_ascii_lowercase().contains(&q)
                || x.workspace_name.to_ascii_lowercase().contains(&q)
                || x.model_id
                    .as_deref()
                    .is_some_and(|m| m.to_ascii_lowercase().contains(&q));
            pass_filter && pass_q
        })
        .collect();

    match s.usage_session_sort {
        SessionUsageSort::Tokens => items.sort_by_key(|a| std::cmp::Reverse(a.tokens.total())),
        SessionUsageSort::Cost => items.sort_by(|a, b| {
            b.cost_usd
                .partial_cmp(&a.cost_usd)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        SessionUsageSort::CacheMiss => {
            items.sort_by_key(|a| a.tokens.cache_hit_pct());
        }
        SessionUsageSort::Duration => items.sort_by_key(|a| std::cmp::Reverse(a.active_ms)),
    }

    // Left master list
    let mut filter_pills = row().w_full().gap(4.0).flex_wrap();
    for (f, lbl) in [
        (SessionUsageFilter::All, "All"),
        (SessionUsageFilter::Automations, "Auto"),
        (SessionUsageFilter::CacheBusts, "Busts"),
        (SessionUsageFilter::Subagents, "Subagents"),
    ] {
        let on = s.usage_session_filter == f;
        filter_pills = filter_pills.child(
            row()
                .key(format!("usage-sf-{}", lbl.to_lowercase()))
                .px(7.0)
                .py(3.0)
                .radius(999.0)
                .role("button")
                .label(lbl)
                .focusable(true)
                .fill(if on {
                    mono(0.15)
                } else {
                    mono(0.06)
                })
                .on_press(move |s: &mut App| s.usage_session_filter = f)
                .child(
                    text(lbl)
                        .font(TextStyle::new(11.0, MEDIUM))
                        .color(if on { t.text } else { t.text2 }),
                ),
        );
    }

    let sort_opts = [
        (SessionUsageSort::Tokens, "Tokens"),
        (SessionUsageSort::Cost, "Cost"),
        (SessionUsageSort::CacheMiss, "Cache Miss"),
        (SessionUsageSort::Duration, "Duration"),
    ];
    let sort_lbl = format!(
        "Sort: {}",
        sort_opts
            .iter()
            .find(|(k, _)| *k == s.usage_session_sort)
            .map(|(_, l)| *l)
            .unwrap_or("Tokens")
    );
    let sort_btn = row()
        .key("usage-sess-sort")
        .h(if t.mac() { 22.0 } else { 26.0 })
        .pl(8.0)
        .pr(6.0)
        .gap(5.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(t.control)
        .role("combobox")
        .label(sort_lbl.clone())
        .focusable(true)
        .hover(Color::WHITE.alpha(0.06))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            let mut menu = rune::PopupMenu::new();
            for (kind, lbl) in sort_opts {
                let id = match kind {
                    SessionUsageSort::Tokens => "tokens",
                    SessionUsageSort::Cost => "cost",
                    SessionUsageSort::CacheMiss => "cache_miss",
                    SessionUsageSort::Duration => "duration",
                };
                menu = menu.item(rune::PopupItem::new(id, lbl).checked(s.usage_session_sort == kind));
            }
            tx.popup_menu(menu, String::from("usage-sess-sort"), |s: &mut App, picked, _| {
                if let Some(id) = picked {
                    s.usage_session_sort = match id {
                        "tokens" => SessionUsageSort::Tokens,
                        "cost" => SessionUsageSort::Cost,
                        "cache_miss" => SessionUsageSort::CacheMiss,
                        "duration" => SessionUsageSort::Duration,
                        _ => s.usage_session_sort,
                    };
                }
            });
        })
        .child(text(sort_lbl).font(TextStyle::new(if t.mac() { 11.5 } else { 12.0 }, 400.0)).color(t.text))
        .child(icon(if t.mac() { &ic::UPDOWN } else { &ic::CHEVRON_DOWN }, 9.0).color(t.text2));

    let mut list_rows = col().w_full().px(8.0).pb(10.0).gap(4.0);
    if items.is_empty() {
        list_rows = list_rows.child(row().padding(12.0).child(t.small("No matching sessions.")));
    } else {
        for item in &items {
            let sel = s.usage_sel_session.as_deref() == Some(item.session_id.as_str());
            let sid = item.session_id.clone();
            let cache_str = item
                .tokens
                .cache_hit_pct()
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "–".into());
            let mut r = col()
                .key(format!("usage-sess-{}", item.session_id))
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(4.0)
                .radius(t.row_radius)
                .role("button")
                .label(item.title.clone())
                .focusable(true)
                .on_press(move |s: &mut App| s.select_usage_session(sid.clone()))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .justify_between()
                        .center_y()
                        .child(t.strong(item.title.clone()).truncate().grow(1.0).min_w(0.0))
                        .child(t.mono_small(compact_tokens(item.tokens.total())).color(t.text)),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .justify_between()
                        .center_y()
                        .child(
                            t.faint(format!(
                                "{} · {}",
                                item.workspace_name,
                                item.agent.display_name()
                            ))
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                        )
                        .child(t.faint(format!("{cache_str} · {}", fmt_usd(item.cost_usd)))),
                );
            if item.cache_busts > 0 || item.compactions > 0 || item.subagent_count > 0 {
                let mut badges = row().gap(4.0).flex_wrap();
                if item.cache_busts > 0 {
                    badges = badges.child(pill_dot(
                        format!("{} bust", item.cache_busts),
                        status_danger_text(t),
                        pill_bg(),
                        status_danger_bar(t),
                    ));
                }
                if item.compactions > 0 {
                    badges = badges.child(pill(
                        format!("{} compact", item.compactions),
                        status_warn_text(t),
                        pill_bg(),
                    ));
                }
                if item.subagent_count > 0 {
                    badges = badges.child(pill(
                        format!("{} sub", item.subagent_count),
                        pill_fg(),
                        pill_bg(),
                    ));
                }
                r = r.child(badges);
            }
            r = if sel {
                r.fill(t.row_selected)
            } else {
                r.hover(t.row_hover)
            };
            list_rows = list_rows.child(r);
        }
    }

    let left = col()
        .key("usage-sessions-list")
        .w(list_w)
        .h_full()
        .min_h(0.0)
        .fill(Color::WHITE.alpha(0.025))
        .border_sides([0.0, 0.5, 0.0, 0.0], t.sep)
        .child(
            col()
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .child(filter_field(
                    t,
                    "usage-sess-search",
                    &s.usage_session_search,
                    "Filter sessions",
                    |s| &mut s.usage_session_search,
                ))
                .child(filter_pills)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .gap(6.0)
                        .child(t.faint(format!(
                            "{} {}",
                            items.len(),
                            if items.len() == 1 { "session" } else { "sessions" }
                        )))
                        .child(sort_btn),
                ),
        )
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(list_rows),
        );

    // Right forensics inspector
    let right_body = if let Some(ref det) = s.usage_session_detail {
        session_forensics_inspector(det, t)
    } else if let Some(ref err) = s.usage_session_error {
        let retry_sid = s.usage_sel_session.clone();
        let mut box_col = col()
            .key("usage-session-error")
            .padding(24.0)
            .gap(10.0)
            .child(t.strong("Could not load session forensics"))
            .child(t.small(err.clone()).color(status_danger_text(t)).wrap_anywhere());
        if let Some(sid) = retry_sid {
            box_col = box_col.child(row().child(t.button("Try Again", Btn::Default, None, move |s| s.select_usage_session(sid.clone()))));
        }
        box_col
    } else if s.usage_sel_session.is_some() {
        row()
            .padding(24.0)
            .gap(8.0)
            .center_y()
            .child(
                icon(&ic::SPINNER, 14.0)
                    .color(t.text2)
                    .looping(rune::LoopSpec::rotation(0.9)),
            )
            .child(t.small("Loading session forensics…"))
    } else {
        row()
            .padding(24.0)
            .child(t.small("Select a session on the left to inspect its turn-by-turn forensics."))
    };

    let right = col()
        .key("usage-session-inspector")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(right_body);

    row()
        .key("usage-sessions")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(left)
        .child(right)
}

fn session_forensics_inspector(d: &SessionUsageDetail, t: &Theme) -> El {
    let s = &d.summary;
    let sid_open = s.session_id.clone();

    let header = row()
        .w_full()
        .justify_between()
        .center_y()
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(t.strong(s.title.clone()).truncate())
                .child(
                    row()
                        .gap(6.0)
                        .flex_wrap()
                        .center_y()
                        .child(t.faint(format!(
                            "{} · {} · {}",
                            s.workspace_name,
                            s.agent.display_name(),
                            s.model_id.as_deref().unwrap_or("default")
                        )))
                        .child(pill(source_label(s.source), t.text2, Color::WHITE.alpha(0.07)))
                        .child(billing_pill(t, s.billing)),
                ),
        )
        .child(
            t.button("Open Session →", Btn::Default, None, move |app| {
                super::close(app);
                app.open_session(&sid_open);
            })
            .key("usage-open-session"),
        );

    // Context Fill by Turn chart
    let max_ctx = d
        .turns
        .iter()
        .map(|tp| tp.context_tokens)
        .max()
        .unwrap_or(0)
        .max(d.peak_context_tokens)
        .max(1);
    let mut turn_bars = row().w_full().h(96.0).gap(4.0).items_end().pt(6.0);
    if d.turns.is_empty() {
        turn_bars = turn_bars.child(t.small("No completed turns recorded yet."));
    } else {
        for tp in &d.turns {
            let h = ((tp.context_tokens as f64 / max_ctx as f64) * 76.0).max(4.0) as f32;
            let bar_col = if tp.cache_bust {
                status_danger_bar(t)
            } else if tp.compaction_drop_tokens > 0 {
                status_warn_bar(t)
            } else {
                mono(0.60)
            };
            let tip = format!(
                "Turn {}: ctx {}, {} tok ({} cached){}{}",
                tp.turn_index,
                compact_tokens(tp.context_tokens),
                compact_tokens(tp.tokens.total()),
                compact_tokens(tp.tokens.cache_read),
                if tp.cache_bust { " · CACHE BUST" } else { "" },
                if tp.compaction_drop_tokens > 0 {
                    format!(" · compacted -{}", compact_tokens(tp.compaction_drop_tokens))
                } else {
                    String::new()
                }
            );
            turn_bars = turn_bars.child(
                col()
                    .grow(1.0)
                    .min_w(10.0)
                    .max_w(28.0)
                    .gap(3.0)
                    .items_center()
                    .justify_end()
                    .help(tip)
                    .child(el().w_full().h(h).radius(2.5).fill(bar_col))
                    .child(text(format!("T{}", tp.turn_index)).font(TextStyle::new(9.5, 400.0)).color(t.text3)),
            );
        }
    }
    let ctx_win_lbl = d
        .context_window_size
        .map(|w| format!("Peak {} / {}", compact_tokens(d.peak_context_tokens), compact_tokens(w)))
        .unwrap_or_else(|| format!("Peak {}", compact_tokens(d.peak_context_tokens)));

    let curve_card = usage_card(t)
        .key("usage-session-curve")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(t.strong("Context Fill by Turn"))
                .child(t.faint(format!(
                    "{ctx_win_lbl} · Startup ~{}",
                    compact_tokens(d.startup_baseline_tokens)
                ))),
        )
        .child(turn_bars);

    // 5-Way Token Anatomy
    let anatomy = usage_card(t)
        .key("usage-session-anatomy")
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(t.strong("Token Anatomy"))
                .child(t.mono_small(format!(
                    "{} total · {} · {} API calls",
                    compact_tokens(s.tokens.total()),
                    fmt_usd(s.cost_usd),
                    d.api_calls
                ))),
        )
        .child(segmented_bar(
            &[
                (s.tokens.cache_read, step_1()),
                (s.tokens.cache_write, step_2()),
                (s.tokens.fresh_input, step_3()),
                (s.tokens.output, step_4()),
                (s.tokens.thought, step_5()),
            ],
            7.0,
        ))
        .child(
            row()
                .w_full()
                .gap(14.0)
                .flex_wrap()
                .child(dot_legend(t, step_1(), format!("Cache read {}", compact_tokens(s.tokens.cache_read))))
                .child(dot_legend(t, step_2(), format!("Cache write {}", compact_tokens(s.tokens.cache_write))))
                .child(dot_legend(t, step_3(), format!("Fresh in {}", compact_tokens(s.tokens.fresh_input))))
                .child(dot_legend(t, step_4(), format!("Output {}", compact_tokens(s.tokens.output))))
                .child(dot_legend(t, step_5(), format!("Thinking {}", compact_tokens(s.tokens.thought)))),
        )
        .child(t.faint(format!(
            "Active {} · Approval wait {} · Rewound {} ({} edits){}{}",
            span(s.active_ms),
            span(s.wait_ms),
            compact_tokens(s.rewound_tokens),
            s.rewound_count,
            d.avg_ttft_ms
                .map(|v| format!(" · TTFT {v}ms"))
                .unwrap_or_default(),
            d.avg_tok_per_sec
                .map(|v| format!(" · {v:.1} tok/s"))
                .unwrap_or_default()
        )));

    // Tool payloads + Subagents side by side
    let mut payloads_card = usage_card(t)
        .grow(1.0)
        .min_w(240.0)
        .padding(14.0)
        .gap(6.0)
        .child(t.strong("Top Tool Payloads"));
    if d.tool_payloads.is_empty() {
        payloads_card = payloads_card.child(t.small("No tool payloads recorded."));
    } else {
        for tp in d.tool_payloads.iter().take(6) {
            payloads_card = payloads_card.child(
                row()
                    .w_full()
                    .justify_between()
                    .gap(8.0)
                    .child(t.mono_small(tp.name.clone()).color(t.text).truncate().grow(1.0).min_w(0.0))
                    .child(t.faint(format!("{}× · {} tok", tp.calls, compact_tokens(tp.payload_tokens)))),
            );
        }
    }

    let mut sub_card = usage_card(t)
        .grow(1.0)
        .min_w(240.0)
        .padding(14.0)
        .gap(6.0)
        .child(t.strong("Subagents & Side Turns"));
    if d.subagents.is_empty() && d.side_questions_count == 0 {
        sub_card = sub_card.child(t.small("No subagents or /btw side turns."));
    } else {
        for sub in d.subagents.iter().take(6) {
            sub_card = sub_card.child(
                row()
                    .w_full()
                    .justify_between()
                    .gap(8.0)
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(t.small(sub.description.clone()).color(t.text).truncate())
                            .child(t.faint(format!(
                                "{}{} · {} tools",
                                sub.agent_type,
                                sub.model_id
                                    .as_deref()
                                    .map(|m| format!(" ({m})"))
                                    .unwrap_or_default(),
                                sub.tool_calls
                            ))),
                    )
                    .child(t.mono_small(compact_tokens(sub.tokens.max(sub.report_tokens)))),
            );
        }
        if d.side_questions_count > 0 || d.side_and_title_tokens > 0 {
            sub_card = sub_card.child(t.faint(format!(
                "/btw side questions: {} ({} tokens)",
                d.side_questions_count,
                compact_tokens(d.side_and_title_tokens)
            )));
        }
    }

    // Session Internals technical grid (2 equal columns per row, wrapping cleanly so
    // long mono values never spill into neighbouring cells).
    let i = &d.internals;
    let kv = |key: &str, k: &str, v: String| {
        col()
            .key(format!("usage-int-{key}"))
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(t.faint(k))
            .child(t.mono_small(v).color(t.text).wrap_anywhere())
    };
    let kv_row = |a: El, b: El| row().w_full().gap(16.0).child(a).child(b);
    let cgroup_mem = match (i.cgroup_current_bytes, i.cgroup_peak_bytes) {
        (Some(cur), Some(pk)) => format!("{} (peak {})", fmt_bytes(cur), fmt_bytes(pk)),
        (Some(cur), None) => fmt_bytes(cur),
        (None, Some(pk)) => format!("peak {}", fmt_bytes(pk)),
        (None, None) => "N/A".into(),
    };

    let internals_card = usage_card(t)
        .key("usage-session-internals")
        .w_full()
        .padding(14.0)
        .gap(12.0)
        .child(t.strong("Session Internals"))
        .child(kv_row(
            kv(
                "tools",
                "Tools",
                format!(
                    "{} total ({} ok · {} err · {} denied)",
                    i.tools_total, i.tools_ok, i.tools_failed, i.tools_denied
                ),
            ),
            kv(
                "latency",
                "Tool latency",
                format!(
                    "p50 {} · p95 {}",
                    i.p50_tool_ms.map(fmt_ms).unwrap_or_else(|| "–".into()),
                    i.p95_tool_ms.map(fmt_ms).unwrap_or_else(|| "–".into())
                ),
            ),
        ))
        .child(kv_row(
            kv(
                "sandbox",
                "Sandbox & Net",
                format!(
                    "{} sandbox denied · {} net denied · {} hosts",
                    i.sandbox_denials, i.net_denied, i.allowed_hosts_count
                ),
            ),
            kv(
                "git",
                "Git & History",
                format!(
                    "{} · {} checkpoints · {} events",
                    if i.is_fork { "Forked" } else { "Root" },
                    i.checkpoints_count,
                    i.events_count
                ),
            ),
        ))
        .child(kv_row(
            kv(
                "queue",
                "Queue",
                format!("{} queued · {} dropped", i.prompts_queued, i.prompts_dropped),
            ),
            kv("ram", "Cgroup RAM", cgroup_mem),
        ))
        .child(kv_row(
            kv(
                "cpu",
                "Cgroup CPU / OOM",
                format!(
                    "{} · {} OOM",
                    i.cgroup_cpu_ms
                        .map(|ms| fmt_ms(ms as i64))
                        .unwrap_or_else(|| "N/A".into()),
                    i.cgroup_oom_kills.unwrap_or(0)
                ),
            ),
            kv(
                "disk",
                "Worktree Disk",
                i.worktree_bytes
                    .map(fmt_bytes)
                    .unwrap_or_else(|| "–".into()),
            ),
        ))
        .child(footnote(
            t,
            "Linux cgroup telemetry appears for live sandboxed sessions; worktree disk excludes .git, node_modules, and target.",
        ));

    col()
        .w_full()
        .padding(18.0)
        .gap(14.0)
        .child(header)
        .child(curve_card)
        .child(anatomy)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .flex_wrap()
                .child(payloads_card)
                .child(sub_card),
        )
        .child(internals_card)
}
