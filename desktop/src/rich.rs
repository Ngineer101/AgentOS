//! Rich interactive chat blocks and Mermaid diagrams for the desktop transcript.
//!
//! Renders non-blocking structured output fences (`steps`, `chips`, `summary`,
//! `compare`) via `rune_kit::markdown::MarkdownRenderers`, native GFM callout
//! titles (`alert_title`), interactive local task checkboxes (`apply_task_overrides`),
//! and a fullscreen lightbox for Mermaid diagrams (`diagram_viewer`).

use crate::icons as ic;
use crate::look::{Theme, MEDIUM, PRESS_SCALE};
use crate::model::App;
use crate::view::clip;
use agenthost_proto::MessagePinKind;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use rune_kit::markdown::{AlertKind, FenceContext, MarkdownRenderers};
use rune_kit::{Kit, MarkdownStyle};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// Data models & lenient parsers (shared format with iOS)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepItem {
    pub title: String,
    pub detail: Option<String>,
    pub default_done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepsBlock {
    pub title: Option<String>,
    pub items: Vec<StepItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipItem {
    pub label: String,
    pub prompt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryTone {
    Neutral,
    Ok,
    Warn,
    Danger,
    Accent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryRow {
    pub key: String,
    pub value: String,
    pub badge: Option<String>,
    pub tone: SummaryTone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryBlock {
    pub title: Option<String>,
    pub rows: Vec<SummaryRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparePointKind {
    Pro,
    Con,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareOption {
    pub title: String,
    pub recommended: bool,
    pub summary: Option<String>,
    pub points: Vec<(ComparePointKind, String)>,
}

/// Parse a ```` ```steps ```` or ```` ```checklist ```` fence.
pub fn parse_steps(src: &str) -> StepsBlock {
    let mut title: Option<String> = None;
    let mut items: Vec<StepItem> = Vec::new();
    for raw in src.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if title.is_none() && items.is_empty() {
            if trimmed.starts_with('#') {
                let h = trimmed.trim_start_matches('#').trim();
                if !h.is_empty() {
                    title = Some(h.to_string());
                    continue;
                }
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.trim().eq_ignore_ascii_case("title") && !v.trim().is_empty() {
                    title = Some(v.trim().to_string());
                    continue;
                }
            }
        }
        let indented = raw.starts_with("  ") || raw.starts_with('\t');
        if indented && !looks_like_step_prefix(trimmed) {
            if let Some(last) = items.last_mut() {
                match &mut last.detail {
                    Some(d) => {
                        d.push('\n');
                        d.push_str(trimmed);
                    }
                    None => last.detail = Some(trimmed.to_string()),
                }
                continue;
            }
        }
        let (done, rest) = strip_step_prefix(trimmed);
        if rest.is_empty() {
            continue;
        }
        let (step_title, detail) = split_step_detail(rest);
        items.push(StepItem {
            title: step_title,
            detail,
            default_done: done,
        });
    }
    StepsBlock { title, items }
}

fn looks_like_step_prefix(s: &str) -> bool {
    s.starts_with("- [ ]")
        || s.starts_with("- [x]")
        || s.starts_with("- [X]")
        || s.starts_with("* [ ]")
        || s.starts_with("* [x]")
        || s.starts_with("* [X]")
        || s.starts_with("[ ]")
        || s.starts_with("[x]")
        || s.starts_with("[X]")
        || s.starts_with("- ")
        || s.starts_with("* ")
        || strip_ordered_prefix(s).is_some()
}

fn strip_ordered_prefix(s: &str) -> Option<&str> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let after = &s[digits..];
    let after = after.strip_prefix('.').or_else(|| after.strip_prefix(')'))?;
    after.strip_prefix(' ').map(str::trim_start)
}

fn strip_step_prefix(s: &str) -> (bool, &str) {
    for p in ["- [x] ", "- [X] ", "* [x] ", "* [X] ", "[x] ", "[X] "] {
        if let Some(r) = s.strip_prefix(p) {
            return (true, r.trim());
        }
    }
    for p in ["- [ ] ", "* [ ] ", "[ ] "] {
        if let Some(r) = s.strip_prefix(p) {
            return (false, r.trim());
        }
    }
    if let Some(r) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) {
        return (false, r.trim());
    }
    if let Some(r) = strip_ordered_prefix(s) {
        return (false, r.trim());
    }
    (false, s)
}

fn split_step_detail(s: &str) -> (String, Option<String>) {
    for sep in [" :: ", " | "] {
        if let Some((head, tail)) = s.split_once(sep) {
            let h = head.trim();
            let t = tail.trim();
            if !h.is_empty() && !t.is_empty() {
                return (h.to_string(), Some(t.to_string()));
            }
        }
    }
    (s.to_string(), None)
}

/// Parse a ```` ```chips ```` / ```` ```actions ```` / ```` ```replies ```` fence.
pub fn parse_chips(src: &str) -> Vec<ChipItem> {
    let mut out = Vec::new();
    for raw in src.lines() {
        let mut line = raw.trim();
        if line.is_empty() {
            continue;
        }
        line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| strip_ordered_prefix(line))
            .unwrap_or(line)
            .trim();
        if line.is_empty() {
            continue;
        }
        let (label, prompt) = match line.split_once('|') {
            Some((l, p)) if !l.trim().is_empty() && !p.trim().is_empty() => {
                (l.trim().to_string(), p.trim().to_string())
            }
            _ => (line.to_string(), line.to_string()),
        };
        out.push(ChipItem { label, prompt });
        if out.len() >= 8 {
            break;
        }
    }
    out
}

/// Parse a ```` ```summary ```` / ```` ```metrics ```` / ```` ```kv ```` fence.
pub fn parse_summary(src: &str) -> SummaryBlock {
    let mut title: Option<String> = None;
    let mut rows: Vec<SummaryRow> = Vec::new();
    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if title.is_none() && rows.is_empty() {
            if line.starts_with('#') {
                let h = line.trim_start_matches('#').trim();
                if !h.is_empty() {
                    title = Some(h.to_string());
                    continue;
                }
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("title") && !v.trim().is_empty() {
                    title = Some(v.trim().to_string());
                    continue;
                }
            }
        }
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line)
            .trim();
        let Some((k, rest)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let rest = rest.trim();
        if key.is_empty() || rest.is_empty() {
            continue;
        }
        let parts: Vec<&str> = rest.split('|').map(str::trim).collect();
        let value = parts.first().copied().unwrap_or(rest).to_string();
        let mut tone = SummaryTone::Neutral;
        let mut badge: Option<String> = None;
        for tag in parts.iter().skip(1).copied().filter(|s| !s.is_empty()) {
            match tag.to_ascii_lowercase().as_str() {
                "ok" | "green" | "pass" | "done" => tone = SummaryTone::Ok,
                "warn" | "warning" | "amber" | "orange" => tone = SummaryTone::Warn,
                "danger" | "error" | "fail" | "red" => tone = SummaryTone::Danger,
                "accent" | "info" | "blue" => tone = SummaryTone::Accent,
                _ if badge.is_none() => {
                    badge = Some(tag.to_string());
                    if tone == SummaryTone::Neutral {
                        tone = SummaryTone::Accent;
                    }
                }
                _ => {}
            }
        }
        rows.push(SummaryRow {
            key: key.to_string(),
            value,
            badge,
            tone,
        });
    }
    SummaryBlock { title, rows }
}

/// Parse a ```` ```compare ```` / ```` ```options ```` fence.
pub fn parse_compare(src: &str) -> Vec<CompareOption> {
    let mut out: Vec<CompareOption> = Vec::new();
    let mut cur: Option<CompareOption> = None;

    let flush = |out: &mut Vec<CompareOption>, cur: &mut Option<CompareOption>| {
        if let Some(opt) = cur.take() {
            if !opt.title.is_empty() {
                out.push(opt);
            }
        }
    };

    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line == "---" || line == "***" {
            flush(&mut out, &mut cur);
            continue;
        }
        if let Some(h) = line.strip_prefix("## ").or_else(|| line.strip_prefix("### ")).or_else(|| line.strip_prefix("# ")) {
            flush(&mut out, &mut cur);
            let (title, recommended) = parse_recommended_heading(h.trim());
            cur = Some(CompareOption {
                title,
                recommended,
                summary: None,
                points: Vec::new(),
            });
            continue;
        }
        if cur.is_none() {
            let (title, recommended) = parse_recommended_heading(line);
            cur = Some(CompareOption {
                title,
                recommended,
                summary: None,
                points: Vec::new(),
            });
            continue;
        }
        let Some(opt) = cur.as_mut() else { continue };
        if let Some(p) = line.strip_prefix("+ ") {
            opt.points.push((ComparePointKind::Pro, p.trim().to_string()));
        } else if let Some(c) = line.strip_prefix("- ") {
            opt.points.push((ComparePointKind::Con, c.trim().to_string()));
        } else if let Some(n) = line.strip_prefix("~ ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("• ")) {
            opt.points.push((ComparePointKind::Note, n.trim().to_string()));
        } else if opt.summary.is_none() {
            opt.summary = Some(line.to_string());
        } else {
            opt.points.push((ComparePointKind::Note, line.to_string()));
        }
    }
    flush(&mut out, &mut cur);
    out.truncate(4);
    out
}

fn parse_recommended_heading(raw: &str) -> (String, bool) {
    for tag in ["[Recommended]", "[recommended]", "(Recommended)", "(recommended)", "[RECOMMENDED]"] {
        if let Some(idx) = raw.find(tag) {
            let mut out = String::with_capacity(raw.len());
            out.push_str(raw[..idx].trim_end());
            let tail = raw[idx + tag.len()..].trim_start();
            if !tail.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(tail);
            }
            return (out, true);
        }
    }
    (raw.to_string(), false)
}

/// Apply local GFM task checkbox overrides (`marker_offset -> checked`) without
/// mutating the original persisted event text.
pub fn apply_task_overrides(src: &str, overrides: &HashMap<usize, bool>) -> String {
    if overrides.is_empty() {
        return src.to_string();
    }
    let mut bytes = src.as_bytes().to_vec();
    for (&off, &checked) in overrides {
        if off + 2 < bytes.len()
            && bytes[off] == b'['
            && bytes[off + 2] == b']'
            && matches!(bytes[off + 1], b' ' | b'x' | b'X' | b'~')
        {
            bytes[off + 1] = if checked { b'x' } else { b' ' };
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| src.to_string())
}

// ---------------------------------------------------------------------------
// Desktop Rune rendering
// ---------------------------------------------------------------------------

/// Context for rendering rich interactive blocks inside a specific transcript reply.
#[derive(Clone)]
pub struct ReplyRenderCtx {
    pub session_id: Option<String>,
    pub event_seq: Option<i64>,
    pub can_prompt: bool,
    pub step_checks: HashMap<String, bool>,
    pub pinned_anchors: HashSet<String>,
}

impl ReplyRenderCtx {
    pub fn plain() -> Self {
        Self {
            session_id: None,
            event_seq: None,
            can_prompt: false,
            step_checks: HashMap::new(),
            pinned_anchors: HashSet::new(),
        }
    }

    pub fn for_event(s: &App, session_id: &str, event_seq: i64) -> Self {
        let prefix = format!("{session_id}:{event_seq}:");
        let step_checks = s
            .step_checks
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let pinned_anchors = s
            .session_message_pins(session_id)
            .iter()
            .filter(|p| p.event_seq == event_seq)
            .filter_map(|p| p.block_anchor.clone())
            .collect();
        Self {
            session_id: Some(session_id.to_string()),
            event_seq: Some(event_seq),
            can_prompt: s.can_prompt(),
            step_checks,
            pinned_anchors,
        }
    }

    fn step_key(&self, fence_index: usize, item_index: usize) -> String {
        match (&self.session_id, self.event_seq) {
            (Some(sid), Some(seq)) => format!("{sid}:{seq}:f{fence_index}:{item_index}"),
            _ => format!("preview:f{fence_index}:{item_index}"),
        }
    }
}

/// Custom title line for GitHub-style callout alerts (`> [!NOTE]`, `[!TIP]`, etc.).
pub fn alert_title_view(title: El, kind: AlertKind, t: &Theme) -> El {
    let (glyph, color) = match kind {
        AlertKind::Note => (&ic::INFO, t.accent_text),
        AlertKind::Tip => (&ic::MEMORY, t.ok),
        AlertKind::Important => (&ic::SPARKLE, t.pr),
        AlertKind::Warning => (&ic::WARN, t.warn),
        AlertKind::Caution => (&ic::ERROR, t.danger),
    };
    row()
        .gap(7.0)
        .center_y()
        .child(icon(glyph, 13.0).color(color).a11y_hidden())
        .child(title)
}

/// Build custom `MarkdownRenderers` for `steps`, `chips`, `summary`, and `compare` fences.
pub fn build_renderers(ctx: ReplyRenderCtx, t: &Theme) -> MarkdownRenderers {
    let mut r = MarkdownRenderers::new();

    // Interactive step / checklist cards.
    let (c1, t1) = (ctx.clone(), t.clone());
    let steps_fn = move |src: &str, fc: &FenceContext<'_>| -> Option<El> {
        render_steps(src, fc, &c1, &t1)
    };
    let (c1b, t1b) = (ctx.clone(), t.clone());
    r = r
        .with_fence("steps", steps_fn)
        .with_fence("checklist", move |src, fc| render_steps(src, fc, &c1b, &t1b));

    // Suggested quick-reply chips.
    let (c2, t2) = (ctx.clone(), t.clone());
    let (c2b, t2b) = (ctx.clone(), t.clone());
    let (c2c, t2c) = (ctx.clone(), t.clone());
    r = r
        .with_fence("chips", move |src, fc| render_chips(src, fc, &c2, &t2))
        .with_fence("actions", move |src, fc| render_chips(src, fc, &c2b, &t2b))
        .with_fence("replies", move |src, fc| render_chips(src, fc, &c2c, &t2c));

    // Compact key-value / metric summary cards.
    let (c3, t3) = (ctx.clone(), t.clone());
    let (c3b, t3b) = (ctx.clone(), t.clone());
    let (c3c, t3c) = (ctx.clone(), t.clone());
    r = r
        .with_fence("summary", move |src, fc| render_summary(src, fc, &c3, &t3))
        .with_fence("metrics", move |src, fc| render_summary(src, fc, &c3b, &t3b))
        .with_fence("kv", move |src, fc| render_summary(src, fc, &c3c, &t3c));

    // Option comparison cards.
    let (c4, t4) = (ctx.clone(), t.clone());
    let (c4b, t4b) = (ctx, t.clone());
    r = r
        .with_fence("compare", move |src, fc| render_compare(src, fc, &c4, &t4))
        .with_fence("options", move |src, fc| render_compare(src, fc, &c4b, &t4b));

    r
}

fn block_actions(
    ctx: &ReplyRenderCtx,
    fence_index: usize,
    title: &str,
    raw_fence: String,
    open: bool,
    t: &Theme,
) -> Option<El> {
    if open {
        return None;
    }
    let copy_src = raw_fence.clone();
    let copy_btn = crate::session::copy_chip("Copy block", t)
        .key(format!("rich-copy-f{fence_index}"))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            tx.copy(copy_src.clone());
            s.notice = Some("Copied".into());
        });
    let mut actions = row().gap(4.0).center_y().child(copy_btn);
    if let (Some(sid), Some(seq)) = (ctx.session_id.clone(), ctx.event_seq) {
        let anchor = format!("fence:{fence_index}");
        let pinned = ctx.pinned_anchors.contains(&anchor);
        let pin_title = title.to_string();
        let pin_excerpt = raw_fence;
        actions = actions.child(
            crate::pins::pin_chip(
                pinned,
                if pinned { "Unpin block" } else { "Pin block" },
                t,
            )
            .key(format!("rich-pin-f{fence_index}"))
            .on_press(move |s: &mut App| {
                s.toggle_message_pin(
                    &sid,
                    seq,
                    Some(anchor.clone()),
                    MessagePinKind::Section,
                    Some(pin_title.clone()),
                    Some(pin_excerpt.clone()),
                );
            }),
        );
    }
    Some(actions)
}

fn render_steps(src: &str, fc: &FenceContext<'_>, ctx: &ReplyRenderCtx, t: &Theme) -> Option<El> {
    let parsed = parse_steps(src);
    if parsed.items.is_empty() {
        return None;
    }
    let mac = t.mac();
    let title = parsed.title.clone().unwrap_or_else(|| "Steps".into());
    let total = parsed.items.len();
    let done_count = parsed
        .items
        .iter()
        .enumerate()
        .filter(|(i, item)| {
            let key = ctx.step_key(fc.index, *i);
            ctx.step_checks.get(&key).copied().unwrap_or(item.default_done)
        })
        .count();
    let all_done = done_count == total && total > 0;
    let pct = (done_count as f32 / total.max(1) as f32).clamp(0.0, 1.0);

    let badge_color = if all_done { t.ok } else { t.text2 };
    let badge_fill = if all_done {
        t.ok.alpha(0.14)
    } else {
        Color::WHITE.alpha(0.07)
    };
    let mut header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(&ic::STEPS, 14.0).color(if all_done { t.ok } else { t.accent_text }))
        .child(
            text(title.clone())
                .font(TextStyle::new(t.fs, MEDIUM))
                .color(t.text)
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(
            row()
                .h(20.0)
                .px(8.0)
                .center()
                .radius(10.0)
                .fill(badge_fill)
                .child(
                    text(format!("{done_count}/{total}"))
                        .font(TextStyle::new(11.0, MEDIUM))
                        .color(badge_color),
                ),
        );
    let raw_fence = format!("```steps\n{}\n```", src.trim());
    if let Some(acts) = block_actions(ctx, fc.index, &title, raw_fence, fc.open, t) {
        header = header.child(acts);
    }

    // Subtle 3pt progress track (proportional flex grow works at any card width).
    let mut track = row()
        .w_full()
        .h(3.0)
        .radius(1.5)
        .clip_rounded(1.5)
        .fill(Color::WHITE.alpha(0.08));
    if pct > 0.0 {
        track = track.child(
            el().grow(pct)
                .h(3.0)
                .radius(1.5)
                .fill(if all_done { t.ok } else { t.accent }),
        );
    }
    if pct < 1.0 {
        track = track.child(el().grow(1.0 - pct).h(3.0));
    }

    let mut list = col().w_full().gap(4.0);
    for (i, item) in parsed.items.iter().enumerate() {
        let key = ctx.step_key(fc.index, i);
        let checked = ctx.step_checks.get(&key).copied().unwrap_or(item.default_done);
        let toggle_key = key.clone();
        let next = !checked;

        let checkbox = row()
            .size(16.0, 16.0)
            .mt(2.0)
            .center()
            .radius(4.0)
            .fill(if checked { t.accent } else { Color::TRANSPARENT })
            .border(
                if checked { 0.0 } else { 1.2 },
                if checked { t.accent } else { t.text3 },
            )
            .child(if checked {
                icon(&ic::CHECK, 10.0).color(Color::WHITE)
            } else {
                el()
            });

        let mut text_col = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(format!("{}. {}", i + 1, item.title))
                    .font(TextStyle::new(t.fs, if checked { 400.0 } else { MEDIUM }))
                    .color(if checked { t.text3 } else { t.text })
                    .wrap_anywhere(),
            );
        if let Some(detail) = &item.detail {
            text_col = text_col.child(
                text(detail.clone())
                    .font(t.font_small())
                    .color(if checked { t.text3 } else { t.text2 })
                    .wrap_anywhere(),
            );
        }

        let item_row = row()
            .key(format!("step-item-f{}-{i}", fc.index))
            .w_full()
            .gap(10.0)
            .items_start()
            .px(8.0)
            .py(6.0)
            .radius(t.row_radius)
            .role("checkbox")
            .checked(checked)
            .label(item.title.clone())
            .focusable(true)
            .hover(t.row_hover)
            .press(Color::WHITE.alpha(0.10))
            .on_press(move |s: &mut App| {
                s.step_checks.insert(toggle_key.clone(), next);
            })
            .child(checkbox)
            .child(text_col);
        list = list.child(item_row);
    }

    let card = col()
        .key(format!("rich-steps-{}", fc.index))
        .w_full()
        .padding(if mac { 12.0 } else { 14.0 })
        .gap(10.0)
        .radius(t.card_radius)
        .fill(t.card)
        .border(if mac { 0.5 } else { 1.0 }, t.card_border)
        .child(header)
        .child(track)
        .child(list);
    Some(t.elevate(card, 1))
}

fn render_chips(src: &str, fc: &FenceContext<'_>, ctx: &ReplyRenderCtx, t: &Theme) -> Option<El> {
    if fc.open {
        return None;
    }
    let chips = parse_chips(src);
    if chips.is_empty() {
        return None;
    }
    let mac = t.mac();
    let h = if mac { 28.0 } else { 32.0 };
    let mut wrap = row()
        .key(format!("rich-chips-{}", fc.index))
        .w_full()
        .gap(8.0)
        .flex_wrap();
    for (i, chip) in chips.into_iter().enumerate() {
        let can = ctx.can_prompt && ctx.session_id.is_some();
        let sid = ctx.session_id.clone();
        let prompt = chip.prompt.clone();
        let help = if chip.prompt != chip.label {
            format!("Send: {}", clip(&chip.prompt, 120))
        } else {
            "Send this reply".into()
        };
        let mut pill = row()
            .key(format!("rich-chip-{}-{i}", fc.index))
            .h(h)
            .px(12.0)
            .gap(6.0)
            .center_y()
            .radius(h / 2.0)
            .fill(if can {
                t.accent.alpha(0.12)
            } else {
                Color::WHITE.alpha(0.05)
            })
            .border(
                if mac { 0.5 } else { 1.0 },
                if can {
                    t.accent.alpha(0.32)
                } else {
                    t.card_border
                },
            )
            .role("button")
            .label(chip.label.clone())
            .help(help)
            .focusable(can)
            .disabled(!can)
            .child(
                text(clip(&chip.label, 64))
                    .font(TextStyle::new(if mac { 12.5 } else { 13.5 }, MEDIUM))
                    .color(if can { t.accent_text } else { t.text3 }),
            )
            .child(icon(&ic::JUMP, 11.0).color(if can { t.accent_text } else { t.text3 }));
        if can {
            pill = pill
                .hover(t.accent.alpha(0.20))
                .press(t.accent.alpha(0.28))
                .press_scale(PRESS_SCALE)
                .on_press(move |s: &mut App| {
                    if let Some(id) = sid.as_deref() {
                        s.send_quick_prompt(id, &prompt);
                    }
                });
        }
        wrap = wrap.child(pill);
    }
    Some(wrap)
}

fn render_summary(src: &str, fc: &FenceContext<'_>, ctx: &ReplyRenderCtx, t: &Theme) -> Option<El> {
    let parsed = parse_summary(src);
    if parsed.rows.is_empty() {
        return None;
    }
    let mac = t.mac();
    let title = parsed.title.clone().unwrap_or_else(|| "Summary".into());
    let mut header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(title.clone())
                .font(TextStyle::new(t.fs, MEDIUM))
                .color(t.text)
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere(),
        );
    let raw_fence = format!("```summary\n{}\n```", src.trim());
    if let Some(acts) = block_actions(ctx, fc.index, &title, raw_fence, fc.open, t) {
        header = header.child(acts);
    }

    let mut body = col().w_full().gap(0.0);
    let n = parsed.rows.len();
    for (i, item) in parsed.rows.iter().enumerate() {
        let tone_color = match item.tone {
            SummaryTone::Neutral => t.text,
            SummaryTone::Ok => t.ok,
            SummaryTone::Warn => t.warn,
            SummaryTone::Danger => t.danger,
            SummaryTone::Accent => t.accent_text,
        };
        let mut val_row = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(8.0)
            .center_y()
            .child(
                text(item.value.clone())
                    .font(TextStyle::new(t.fs, if item.tone == SummaryTone::Neutral { 400.0 } else { MEDIUM }))
                    .color(tone_color)
                    .selectable(true)
                    .wrap_anywhere()
                    .grow(1.0)
                    .min_w(0.0),
            );
        if let Some(badge) = &item.badge {
            val_row = val_row.child(
                row()
                    .h(18.0)
                    .px(7.0)
                    .center()
                    .radius(9.0)
                    .fill(t.accent.alpha(0.14))
                    .child(
                        text(badge.clone())
                            .font(TextStyle::new(10.5, MEDIUM))
                            .color(t.accent_text),
                    ),
            );
        }
        // Fixed columns (`grow(1.0).min_w(0.0)`) with wrapping text so values never spill.
        let mut r = row()
            .w_full()
            .gap(12.0)
            .py(6.0)
            .items_start()
            .child(
                text(item.key.clone())
                    .font(t.font_small())
                    .color(t.text2)
                    .wrap_anywhere()
                    .w(150.0)
                    .shrink(),
            )
            .child(val_row);
        if i + 1 < n {
            r = r.border_sides([0.0, 0.0, if mac { 0.5 } else { 1.0 }, 0.0], t.sep);
        }
        body = body.child(r);
    }

    let card = col()
        .key(format!("rich-summary-{}", fc.index))
        .w_full()
        .padding(if mac { 12.0 } else { 14.0 })
        .gap(6.0)
        .radius(t.card_radius)
        .fill(t.boxed)
        .border(if mac { 0.5 } else { 1.0 }, t.card_border)
        .child(header)
        .child(body);
    Some(t.elevate(card, 1))
}

fn render_compare(src: &str, fc: &FenceContext<'_>, ctx: &ReplyRenderCtx, t: &Theme) -> Option<El> {
    let options = parse_compare(src);
    if options.is_empty() {
        return None;
    }
    let mac = t.mac();
    let title = format!("Comparison ({} options)", options.len());
    let mut header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(title.clone())
                .font(TextStyle::new(t.fs_small, MEDIUM))
                .color(t.text2)
                .grow(1.0)
                .min_w(0.0),
        );
    let raw_fence = format!("```compare\n{}\n```", src.trim());
    if let Some(acts) = block_actions(ctx, fc.index, &title, raw_fence, fc.open, t) {
        header = header.child(acts);
    }

    let side_by_side = options.len() >= 2 && options.len() <= 3 && fc.available_width.is_some_and(|w| w >= 520.0);
    let cards: Vec<El> = options
        .iter()
        .enumerate()
        .map(|(i, opt)| {
            let mut title_row = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(opt.title.clone())
                        .font(TextStyle::new(t.fs, MEDIUM))
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap_anywhere(),
                );
            if opt.recommended {
                title_row = title_row.child(
                    row()
                        .h(18.0)
                        .px(7.0)
                        .center()
                        .radius(9.0)
                        .fill(t.ok.alpha(0.14))
                        .child(text("Recommended").font(TextStyle::new(10.5, MEDIUM)).color(t.ok)),
                );
            }
            let mut card = col()
                .key(format!("rich-compare-{}-{i}", fc.index))
                .padding(11.0)
                .gap(6.0)
                .radius(t.box_radius)
                .fill(if opt.recommended { t.accent.alpha(0.07) } else { t.card })
                .border(
                    if opt.recommended { 1.0 } else if mac { 0.5 } else { 1.0 },
                    if opt.recommended { t.accent.alpha(0.40) } else { t.card_border },
                )
                .child(title_row);
            if let Some(sum) = &opt.summary {
                card = card.child(text(sum.clone()).font(t.font_small()).color(t.text2).wrap_anywhere());
            }
            for (kind, pt) in &opt.points {
                let (mark, col_c) = match kind {
                    ComparePointKind::Pro => ("+", t.ok),
                    ComparePointKind::Con => ("−", t.danger),
                    ComparePointKind::Note => ("•", t.text3),
                };
                card = card.child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .items_start()
                        .child(text(mark).font(TextStyle::new(t.fs_small, MEDIUM)).color(col_c))
                        .child(
                            text(pt.clone())
                                .font(t.font_small())
                                .color(t.text)
                                .selectable(true)
                                .wrap_anywhere()
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                );
            }
            if side_by_side {
                card.grow(1.0).min_w(0.0)
            } else {
                card.w_full()
            }
        })
        .collect();

    let grid = if side_by_side {
        row().w_full().gap(8.0).items_stretch().children(cards)
    } else {
        col().w_full().gap(8.0).children(cards)
    };

    Some(
        col()
            .key(format!("rich-compare-{}", fc.index))
            .w_full()
            .gap(6.0)
            .child(header)
            .child(grid),
    )
}

/// Full-window Mermaid diagram lightbox modal (like `session::image_viewer`).
pub fn diagram_viewer(s: &App, t: &Theme, k: &Kit) -> Option<El> {
    let (sid, seq, src) = s.viewing_diagram.as_ref()?;
    let close = |s: &mut App| s.viewing_diagram = None;
    let copy_src = src.clone();
    let pin_sid = sid.clone();
    let pin_seq = *seq;
    let pin_excerpt = format!("```mermaid\n{}\n```", src.trim());
    let bar = row()
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Diagram")
                .font(TextStyle::new(13.0, MEDIUM))
                .color(Color::WHITE.alpha(0.9))
                .grow(1.0),
        )
        .child(
            t.small_button_tx("Copy Mermaid", move |s: &mut App, tx: &mut Tx| {
                tx.copy(copy_src.clone());
                s.notice = Some("Copied Mermaid source".into());
            }),
        )
        .child(
            t.small_button("Pin Diagram", move |s: &mut App| {
                if pin_seq > 0 && !pin_sid.is_empty() {
                    s.toggle_message_pin(
                        &pin_sid,
                        pin_seq,
                        None,
                        MessagePinKind::Section,
                        Some("Diagram".into()),
                        Some(pin_excerpt.clone()),
                    );
                }
            }),
        )
        .child(
            t.icon_button(&ic::CLOSE, 11.0, "Close (Esc)", move |s: &mut App, _: &mut Tx| {
                close(s);
            })
            .key("diagram-viewer-close"),
        );

    let md_style = MarkdownStyle::from_kit(k).text(t.text);
    let body = match rune_kit::mermaid::drawing(src, &md_style, 1100.0) {
        Some(d) => col()
            .padding(20.0)
            .radius(t.card_radius)
            .fill(t.sheet)
            .border(if t.mac() { 0.5 } else { 1.0 }, t.card_border)
            .child(d.el),
        None => col()
            .padding(20.0)
            .radius(t.card_radius)
            .fill(t.sheet)
            .child(crate::session::pre(t, src.clone())),
    };
    let stage = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .px(24.0)
        .pb(24.0)
        .items_center()
        .child(body);
    Some(
        crate::sheet::scrim("diagram-viewer", 0.88, close).child(
            col()
                .key("diagram-modal")
                .w_full()
                .h_full()
                .modal(true, close)
                .child(bar)
                .child(stage),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steps_chips_summary_and_compare() {
        let steps = parse_steps("# Deploy checklist\n- [x] Build release\n- [ ] Run migrations :: Use prod DSN\n  Double-check backups\n3. Restart host\n");
        assert_eq!(steps.title.as_deref(), Some("Deploy checklist"));
        assert_eq!(steps.items.len(), 3);
        assert!(steps.items[0].default_done);
        assert_eq!(steps.items[1].title, "Run migrations");
        assert_eq!(
            steps.items[1].detail.as_deref(),
            Some("Use prod DSN\nDouble-check backups")
        );
        assert_eq!(steps.items[2].title, "Restart host");

        let chips = parse_chips("- Run tests | Run `cargo test` and report failures\n- Ship it\n");
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[0].label, "Run tests");
        assert_eq!(chips[0].prompt, "Run `cargo test` and report failures");
        assert_eq!(chips[1].label, "Ship it");
        assert_eq!(chips[1].prompt, "Ship it");

        let summary = parse_summary("# Status\nBuild: Green | ok\nLatency: 42ms | p99\n");
        assert_eq!(summary.title.as_deref(), Some("Status"));
        assert_eq!(summary.rows.len(), 2);
        assert_eq!(summary.rows[0].tone, SummaryTone::Ok);
        assert_eq!(summary.rows[1].badge.as_deref(), Some("p99"));

        let cmp = parse_compare("## Dual-key [Recommended]\nZero drops on handoff\n+ Smooth roam\n- More state\n---\n## 0-RTT\n+ Simpler\n- Brief pause\n");
        assert_eq!(cmp.len(), 2);
        assert!(cmp[0].recommended);
        assert_eq!(cmp[0].title, "Dual-key");
        assert_eq!(cmp[0].points.len(), 2);
        assert!(!cmp[1].recommended);
    }

    #[test]
    fn task_overrides_toggle_safely() {
        let src = "- [ ] First\n- [x] Second\n";
        let first_off = src.find('[').unwrap();
        let second_off = src.rfind('[').unwrap();
        let mut ov = HashMap::new();
        ov.insert(first_off, true);
        ov.insert(second_off, false);
        assert_eq!(apply_task_overrides(src, &ov), "- [x] First\n- [ ] Second\n");
    }
}
