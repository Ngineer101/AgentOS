//! The open session: the transcript in a readable column (prompts, replies as Markdown,
//! thoughts, tool calls, blocked hosts, approvals inline) and the composer under it.

use crate::look::MEDIUM;
use crate::bridge::Refresh;
use crate::commands::{label as keys, run, Cmd};
use crate::icons as ic;
use crate::look::{Btn, Theme};
use crate::model::{App, FileState, Menu, Mic, Screen, SentImage};
use crate::view::{clip, human_size, is_web_link};
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use rune_kit::{Kit, Markdown, MarkdownStyle};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// "create_issue" → "create issue".
pub fn humanize(tool: &str) -> String {
    tool.replace(['_', '-'], " ")
}

/// An agent's reply rendered as Markdown. `streaming` is for the reply still arriving.
/// Links open in the browser, but only web and mail links: the text comes from the agent.
///
/// `width` is the column the reply lays out in, when the caller knows it (see [`text_width`]):
/// a table wider than it then scrolls sideways with a scroll bar under it, shown while the
/// pointer is over the table. Without it a wide table still scrolls, with no bar.
/// Each finished code block has a Copy button in its top right corner.
pub(crate) fn reply(src: &str, streaming: bool, width: Option<f32>, t: &Theme, k: &Kit) -> El {
    reply_markdown(src, streaming, width, None, t, k).build(k)
}

/// Render a reply (or pinned excerpt) with full interactive rich blocks (`steps`, `chips`,
/// `summary`, `compare`, Mermaid diagrams, callouts, `<details>`, local task checkboxes).
pub(crate) fn reply_in_context(
    s: &App,
    session_id: Option<&str>,
    event_seq: Option<i64>,
    src: &str,
    streaming: bool,
    width: Option<f32>,
    t: &Theme,
    k: &Kit,
) -> El {
    reply_markdown(src, streaming, width, Some((s, session_id, event_seq)), t, k).build(k)
}

/// A small square Copy button for a corner of what it copies.
pub(crate) fn copy_chip(label: &str, t: &Theme) -> El {
    row()
        .size(24.0, 24.0)
        .center()
        .radius(t.btn_radius)
        .fill(t.window)
        .border(if t.mac() { 0.5 } else { 1.0 }, t.card_border)
        .role("button")
        .label(label.to_string())
        .help("Copy")
        .focusable(true)
        .hover(Color::WHITE.alpha(0.08))
        .press(Color::WHITE.alpha(0.14))
        .child(icon(&ic::COPY, 13.0).color(t.text2))
}

/// A finished reply in the transcript, keyed `key`: [`reply_in_context`], and while the pointer
/// is over it (or the keyboard is in it) Copy and Pin buttons at the right of each table and
/// each heading, plus a subtle whole-reply Copy/Pin action strip.
pub(crate) fn reply_with_copy(
    s: &App,
    session_id: Option<&str>,
    event_seq: Option<i64>,
    key: &str,
    src: &str,
    width: Option<f32>,
    t: &Theme,
    k: &Kit,
) -> El {
    use crate::mdcopy::Kind;
    let parts = crate::mdcopy::parts(src);
    let name = |kind: Kind, i: usize| format!("{}{i}", if kind == Kind::Table { "table-" } else { "section-" });
    let mut md_builder = reply_markdown(src, false, width, Some((s, session_id, event_seq)), t, k);
    if !parts.is_empty() {
        md_builder = md_builder.block_keys(parts.iter().enumerate().map(|(i, p)| (p.at, name(p.kind, i))));
    }
    let md = md_builder.build(k).key("md");
    let own = rune::memo::layout(key);
    let mut c = col().key(key).w_full().hover_group().child(md);
    for (i, p) in parts.into_iter().enumerate() {
        let name = name(p.kind, i);
        let (Some(own), Some(r)) = (own, rune::memo::layout(&format!("{key}/md/{name}"))) else { continue };
        let (label, said, top, right) = match p.kind {
            // In the table's top right corner, as a code block's is.
            Kind::Table => ("Copy table as Markdown", "Copied table as Markdown", 6.0, 6.0),
            // Level with the heading's first line.
            Kind::Section => ("Copy section as Markdown", "Copied section as Markdown", ((r[3].min(30.0) - 24.0) / 2.0).max(0.0), 0.0),
        };
        let source = p.source.clone();
        c = c.child(
            copy_chip(label, t)
                .key(format!("copy-{name}"))
                .help(label)
                .group_opacity(0.0, 1.0)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    tx.copy(source.clone());
                    s.notice = Some(said.into());
                })
                .pin(None, Some((r[1] - own[1] + top).round()), Some(right), None),
        );
        if let (Some(sid), Some(seq)) = (session_id, event_seq) {
            let anchor = p.anchor();
            let pinned = s.find_message_pin(sid, seq, Some(&anchor)).is_some();
            let pin_label = match (p.kind, pinned) {
                (Kind::Table, true) => "Unpin table",
                (Kind::Table, false) => "Pin table",
                (Kind::Section, true) => "Unpin section",
                (Kind::Section, false) => "Pin section",
            };
            let pin_title = p.pin_title();
            let pin_src = p.source;
            let sid_owned = sid.to_string();
            let chip = crate::pins::pin_chip(pinned, pin_label, t)
                .key(format!("pin-{name}"))
                .group_opacity(if pinned { 0.85 } else { 0.0 }, 1.0)
                .on_press(move |s: &mut App| {
                    s.toggle_message_pin(
                        &sid_owned,
                        seq,
                        Some(anchor.clone()),
                        MessagePinKind::Section,
                        Some(pin_title.clone()),
                        Some(pin_src.clone()),
                    );
                })
                .pin(None, Some((r[1] - own[1] + top).round()), Some(right + 28.0), None);
            c = c.child(chip);
        }
    }
    if let (Some(sid), Some(seq)) = (session_id, event_seq) {
        let pinned = s.find_message_pin(sid, seq, None).is_some();
        let sid_owned = sid.to_string();
        let full_src = src.to_string();
        let copy_src = src.to_string();
        let mut bar = row()
            .key(format!("reply-actions-{seq}"))
            .w_full()
            .pt(4.0)
            .gap(4.0)
            .center_y()
            .group_opacity(if pinned { 0.9 } else { 0.0 }, 1.0);
        bar = bar.child(
            copy_chip("Copy reply", t)
                .key(format!("reply-copy-{seq}"))
                .help("Copy reply as Markdown")
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    tx.copy(copy_src.clone());
                    s.notice = Some("Copied reply".into());
                }),
        );
        bar = bar.child(
            crate::pins::pin_chip(
                pinned,
                if pinned { "Unpin reply" } else { "Pin reply to session" },
                t,
            )
            .key(format!("reply-pin-{seq}"))
            .on_press(move |s: &mut App| {
                s.toggle_message_pin(
                    &sid_owned,
                    seq,
                    None,
                    MessagePinKind::Reply,
                    None,
                    Some(full_src.clone()),
                );
            }),
        );
        if pinned {
            bar = bar.child(
                text("Pinned")
                    .font(TextStyle::new(t.fs_small, MEDIUM))
                    .color(t.accent_text)
                    .ml(4.0),
            );
        }
        c = c.child(bar);
    }
    c
}

/// A finished reply's row, built once and kept between commits: what it shows depends only on
/// its text, the look, the column's width, and any local/pinned state belonging to this event,
/// so a long session doesn't build every reply again for each word of the one arriving.
fn settled_reply(s: &App, session_id: &str, e: &Event, t: &Theme, k: &Kit) -> El {
    let key = format!("ev-{}", e.seq);
    let src = e.payload["text"].as_str().unwrap_or("");
    let width = text_width("transcript-rows");
    if std::env::var_os("NO_MEMO").is_some() {
        return reply_with_copy(s, Some(session_id), Some(e.seq), &key, src, width, t, k);
    }
    let step_state: Vec<(&str, bool)> = if s.step_checks.is_empty() {
        Vec::new()
    } else {
        let step_prefix = format!("{session_id}:{}:", e.seq);
        let mut v: Vec<(&str, bool)> = s
            .step_checks
            .iter()
            .filter(|(k, _)| k.starts_with(&step_prefix))
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        v.sort_by_key(|(k, _)| *k);
        v
    };

    let task_state: Vec<(usize, bool)> = if s.task_checks.is_empty() {
        Vec::new()
    } else {
        let mut v: Vec<(usize, bool)> = s
            .task_checks
            .get(&(session_id.to_string(), e.seq))
            .map(|m| m.iter().map(|(&o, &c)| (o, c)).collect())
            .unwrap_or_default();
        v.sort_by_key(|(o, _)| *o);
        v
    };

    let detail_state: Vec<&str> = if s.expanded.is_empty() {
        Vec::new()
    } else {
        let detail_prefix = format!("ev-{}-details-", e.seq);
        let mut v: Vec<&str> = s
            .expanded
            .iter()
            .filter(|k| k.starts_with(&detail_prefix))
            .map(String::as_str)
            .collect();
        v.sort();
        v
    };

    let pins = s.session_message_pins(session_id);
    let pin_state: Vec<Option<&str>> = if pins.is_empty() {
        Vec::new()
    } else {
        let mut v: Vec<Option<&str>> = pins
            .iter()
            .filter(|p| p.event_seq == e.seq)
            .map(|p| p.block_anchor.as_deref())
            .collect();
        v.sort();
        v
    };

    let state_digest = rune::memo::digest(&(step_state, task_state, detail_state, pin_state, s.can_prompt()));
    rune::memo(
        key.clone(),
        (src, t.look as u8, width.map(f32::to_bits), state_digest),
        || reply_with_copy(s, Some(session_id), Some(e.seq), &key, src, width, t, k),
    )
}

/// [`reply`], before it is built.
fn reply_markdown(
    src: &str,
    streaming: bool,
    width: Option<f32>,
    ctx: Option<(&App, Option<&str>, Option<i64>)>,
    t: &Theme,
    k: &Kit,
) -> Markdown {
    let mut st = MarkdownStyle::from_kit(k)
        .text(t.text)
        .body_font(TextStyle::new(t.fs_msg, 400.0).lh((t.fs_msg * 1.6).round()))
        .inline_code_bg(Color::WHITE.alpha(if t.mac() { 0.08 } else { 0.10 }))
        .code_block(Color::BLACK.alpha(0.22), t.card_border)
        .code_block_font(TextStyle::new(t.fs_mono, 400.0).mono().lh((t.fs_mono * 1.55).round()))
        .table_scroll_bar(Color::WHITE.alpha(0.30), Color::WHITE.alpha(0.50));
    if let Some(w) = width {
        st = st.text_width(w).diagram_max_width(w);
    }

    let render_src = if let Some((s, Some(sid), Some(seq))) = ctx {
        if let Some(ov) = s.task_checks.get(&(sid.to_string(), seq)) {
            crate::rich::apply_task_overrides(src, ov)
        } else {
            src.to_string()
        }
    } else {
        src.to_string()
    };

    let render_ctx = match ctx {
        Some((s, Some(sid), Some(seq))) => crate::rich::ReplyRenderCtx::for_event(s, sid, seq),
        _ => crate::rich::ReplyRenderCtx::plain(),
    };

    let chip = copy_chip("Copy code", t);
    let t_code = t.clone();
    let code_ctx = render_ctx.clone();
    let t_diag = t.clone();
    let diag_ctx = render_ctx.clone();
    let t_alert = t.clone();

    let mut md = Markdown::new(render_src)
        .style(st)
        .alerts(true)
        .alert_title(move |title, kind| crate::rich::alert_title_view(title, kind, &t_alert))
        .alert_title_key(t.look as u8)
        .renderers(crate::rich::build_renderers(render_ctx, t))
        .selectable(true)
        .streaming(streaming)
        .scroll_wide(true)
        // A word too long for its line (a hash, a URL, an encoded command) breaks inside it.
        .wrap_anywhere(true)
        .code_frame(move |card, c| {
            // Not while the block is still arriving: half a command is no use on the clipboard.
            if c.open {
                return card;
            }
            let code = c.source.to_string();
            let copy = chip
                .clone()
                .key("copy")
                .on_press(move |s: &mut App, tx: &mut Tx| copy_code(s, &code, tx))
                .pin(None, Some(6.0), Some(6.0), None);
            let mut wrap = col()
                .key(format!("code-{}", c.index))
                .w_full()
                .child(card)
                .child(copy);
            if let (Some(sid), Some(seq)) = (code_ctx.session_id.clone(), code_ctx.event_seq) {
                let anchor = format!("fence:{}", c.index);
                let pinned = code_ctx.pinned_anchors.contains(&anchor);
                let lang = c.language.unwrap_or("");
                let pin_title = if lang.is_empty() {
                    "Code block".to_string()
                } else {
                    format!("Code ({lang})")
                };
                let pin_excerpt = format!("```{lang}\n{}\n```", c.source.trim_end());
                wrap = wrap.child(
                    crate::pins::pin_chip(
                        pinned,
                        if pinned { "Unpin code block" } else { "Pin code block" },
                        &t_code,
                    )
                    .key("pin")
                    .on_press(move |s: &mut App| {
                        s.toggle_message_pin(
                            &sid,
                            seq,
                            Some(anchor.clone()),
                            MessagePinKind::Section,
                            Some(pin_title.clone()),
                            Some(pin_excerpt.clone()),
                        );
                    })
                    .pin(None, Some(6.0), Some(34.0), None),
                );
            }
            wrap
        })
        .diagram_frame(move |card, d| {
            if d.open {
                return col().key(format!("diagram-{}", d.index)).w_full().child(card);
            }
            let src_copy = d.source.to_string();
            let src_expand = d.source.to_string();
            let expand_sid = diag_ctx.session_id.clone().unwrap_or_default();
            let expand_seq = diag_ctx.event_seq.unwrap_or(0);
            let expand_btn = row()
                .size(24.0, 24.0)
                .center()
                .radius(t_diag.btn_radius)
                .fill(t_diag.window)
                .border(if t_diag.mac() { 0.5 } else { 1.0 }, t_diag.card_border)
                .role("button")
                .label("Expand diagram")
                .help("Open diagram larger")
                .focusable(true)
                .hover(Color::WHITE.alpha(0.08))
                .press(Color::WHITE.alpha(0.14))
                .key(format!("diagram-expand-{}", d.index))
                .on_press(move |s: &mut App| {
                    s.viewing_diagram = Some((expand_sid.clone(), expand_seq, src_expand.clone()));
                })
                .child(icon(&ic::EXPAND, 12.0).color(t_diag.text2));
            let copy_btn = copy_chip("Copy Mermaid", &t_diag)
                .key("diagram-copy")
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    tx.copy(src_copy.clone());
                    s.notice = Some("Copied Mermaid source".into());
                });
            let mut bar = row().gap(4.0).center_y().child(expand_btn).child(copy_btn);
            if let (Some(sid), Some(seq)) = (diag_ctx.session_id.clone(), diag_ctx.event_seq) {
                let anchor = format!("fence:{}", d.index);
                let pinned = diag_ctx.pinned_anchors.contains(&anchor);
                let pin_excerpt = format!("```mermaid\n{}\n```", d.source.trim());
                bar = bar.child(
                    crate::pins::pin_chip(
                        pinned,
                        if pinned { "Unpin diagram" } else { "Pin diagram" },
                        &t_diag,
                    )
                    .key("diagram-pin")
                    .on_press(move |s: &mut App| {
                        s.toggle_message_pin(
                            &sid,
                            seq,
                            Some(anchor.clone()),
                            MessagePinKind::Section,
                            Some("Diagram".into()),
                            Some(pin_excerpt.clone()),
                        );
                    }),
                );
            }
            col()
                .key(format!("diagram-{}", d.index))
                .w_full()
                .child(card)
                .child(bar.pin(None, Some(8.0), Some(8.0), None))
        })
        .on_link(|s: &mut App, url: &str| {
            if is_web_link(url) {
                s.open_queue.push(url.to_string());
            }
        });

    if let Some((s, Some(sid), Some(seq))) = ctx {
        let expanded_details: HashMap<usize, bool> = s
            .expanded
            .iter()
            .filter_map(|k| {
                let rest = k.strip_prefix(&format!("ev-{seq}-details-"))?;
                let idx = rest.parse::<usize>().ok()?;
                Some((idx, true))
            })
            .collect();
        let closed_details: HashSet<usize> = s
            .expanded
            .iter()
            .filter_map(|k| {
                let rest = k.strip_prefix(&format!("ev-{seq}-details-closed-"))?;
                rest.parse::<usize>().ok()
            })
            .collect();
        md = md.details(
            move |idx, default_open| {
                if expanded_details.contains_key(&idx) {
                    true
                } else if closed_details.contains(&idx) {
                    false
                } else {
                    default_open
                }
            },
            move |s: &mut App, idx, next_open, _: &mut Tx| {
                let open_k = format!("ev-{seq}-details-{idx}");
                let closed_k = format!("ev-{seq}-details-closed-{idx}");
                if next_open {
                    s.expanded.remove(&closed_k);
                    s.expanded.insert(open_k);
                } else {
                    s.expanded.remove(&open_k);
                    s.expanded.insert(closed_k);
                }
            },
        );
        if !streaming {
            let sid_task = sid.to_string();
            md = md.on_task(move |s: &mut App, _block_key, offset, checked| {
                s.toggle_task_check(&sid_task, seq, offset, checked);
            });
        }
    }

    md
}

/// Put a code block's text on the clipboard and say so.
pub(crate) fn copy_code(s: &mut App, code: &str, tx: &mut Tx) {
    tx.copy(code.to_string());
    s.notice = Some("Copied code".into());
}

/// The width of the element keyed `key` as last laid out, to hand [`reply`] as its column.
pub(crate) fn text_width(key: &str) -> Option<f32> {
    rune::memo::layout_with(key, |r| r[2].round()).filter(|w| *w > 0.0)
}

/// The readable column, centred.
fn column(t: &Theme, inner: El) -> El {
    // Room at the sides for the transcript's lines ([`to_top_button`]) in a narrow window.
    row().w_full().px(28.0).justify_center().child(inner.w_full().max_w(t.column))
}

/// One row of the transcript, as [`plan`] lays the session's events out: which events it
/// draws, by their place in the session's list. Only the rows near the part of the transcript
/// on screen are built ([`transcript_row`]), so a long session costs what its visible part costs.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// A message where its turn began, or (`not_sent`, with whether it can go again) where it
    /// was dropped. `editable`: whether it can be rewound and edited in-place.
    Moved { prompt: usize, not_sent: Option<bool>, editable: bool },
    /// Subagents started together, by their calls.
    Agents { key: String, calls: Vec<String> },
    /// Tool calls and thoughts in a row, folded into one line: each with the event after it's
    /// time and its result.
    Activity(Vec<(usize, Option<i64>, Option<usize>)>),
    /// One event's own row.
    Event { at: usize, next_ts: Option<i64>, result: Option<usize>, editable: bool },
    /// One or more consecutive identical `session.state` failures collapsed into a single card.
    SessionFailed { at: usize, count: usize },
    /// A forkable point in the conversation (ACP `cursor_update`, protocol 28).
    ForkPoint { cursor_id: String, has_checkpoint: bool },
    /// The reply arriving now.
    Live,
    Working(&'static str),
    /// "N messages held", while the queue is paused.
    Held(usize),
    /// A message waiting for its turn; `queued` while it can still be changed or taken back.
    Waiting { prompt: usize, queued: bool },
    /// A message just sent, which the host hasn't answered for yet.
    Pending(usize),
    /// The session's history hasn't arrived yet.
    Loading,
    Empty,
}

/// Whether [`event_row`] draws anything for `e`. What it says no to is never a row.
fn shows(e: &Event) -> bool {
    let p = &e.payload;
    match e.kind {
        EventType::ToolResult
        | EventType::SideQuestion
        | EventType::SideMessage
        | EventType::SideEnd
        | EventType::SubagentMessage
        | EventType::PromptDropped
        | EventType::SessionCursor
        | EventType::SessionRewound => false,
        EventType::AgentFile => crate::agentfile::parse(e).is_some(),
        EventType::SessionState => {
            matches!(p["state"].as_str(), Some("failed" | "ended")) || p.get("forked_from").is_some()
        }
        EventType::TurnEnd => p["stop_reason"].as_str() != Some("end_turn"),
        _ => true,
    }
}

/// Compute which active sent prompts in `events` can be rewound and edited in-place.
fn editable_sent_prompts(s: &App, sess: &Session, events: &[Event], rewound: &[bool]) -> std::collections::HashSet<i64> {
    use std::collections::HashSet;
    let mut out = HashSet::new();
    if !s.host_can_edit_prompts()
        || sess.archived_at.is_some()
        || !matches!(sess.state, SessionState::Idle | SessionState::Running | SessionState::WaitingApproval)
    {
        return out;
    }
    let mut dropped: HashSet<i64> = HashSet::new();
    let mut started_at: HashMap<i64, i64> = HashMap::new();
    let mut cursors: Vec<i64> = Vec::new();
    // The newest handoff to another agent (`agent.changed`): what is older was said to an
    // agent whose conversation this one cannot rewind, so its cursors don't count, and a
    // message from before it (or the first after it) is answered afresh, with the host's
    // brief of what came before. As the host decides (`resolve_edit_plan`).
    let seam = events.iter().enumerate().filter(|(i, e)| !rewound[*i] && e.kind == EventType::AgentChanged).map(|(_, e)| e.seq).max().unwrap_or(0);
    for (i, e) in events.iter().enumerate() {
        if rewound[i] {
            continue;
        }
        match e.kind {
            EventType::PromptDropped => {
                if let Some(p) = e.payload["prompt_seq"].as_i64() {
                    dropped.insert(p);
                }
            }
            EventType::SessionState if e.payload["state"] == "running" => {
                if let Some(p) = e.payload["prompt_seq"].as_i64() {
                    started_at.insert(p, e.seq);
                }
            }
            EventType::SessionCursor if e.payload["can_fork"] == true && e.seq >= seam => {
                if e.payload["cursor_id"].as_str().is_some_and(|c| !c.is_empty()) {
                    cursors.push(e.payload["cutoff_seq"].as_i64().unwrap_or(e.seq));
                }
            }
            _ => {}
        }
    }
    let mut started_prompts: Vec<(i64, i64)> = Vec::new();
    for (i, e) in events.iter().enumerate() {
        if rewound[i] || e.kind != EventType::Prompt || dropped.contains(&e.seq) {
            continue;
        }
        if e.payload["tracked"] == true {
            if let Some(&run_seq) = started_at.get(&e.seq) {
                started_prompts.push((e.seq, run_seq));
            }
        } else {
            started_prompts.push((e.seq, e.seq));
        }
    }
    for &(pseq, turn_start) in &started_prompts {
        let has_earlier = started_prompts.iter().any(|&(o, os)| o != pseq && os < turn_start);
        if !has_earlier && sess.forked_from.is_none() {
            out.insert(pseq);
            continue;
        }
        if seam > 0 && !started_prompts.iter().any(|&(o, os)| o != pseq && os > seam && os < turn_start) {
            out.insert(pseq);
            continue;
        }
        if sess.side_questions {
            let has_cursor = cursors.iter().any(|&c_cutoff| {
                c_cutoff < turn_start
                    && !started_prompts.iter().any(|&(o, os)| o != pseq && os > c_cutoff && os < turn_start)
            });
            if has_cursor {
                out.insert(pseq);
            }
        }
    }
    out
}

/// The transcript's rows, top to bottom, each with its key.
fn plan(s: &App, sess: &Session, id: &str) -> Vec<(String, Row)> {
    let tr = s.transcripts.get(id);
    let events: &[Event] = tr.map(|t| t.events.as_slice()).unwrap_or(&[]);
    let rewound = agenthost_proto::rewound_mask(events);
    let editable = editable_sent_prompts(s, sess, events, &rewound);
    let mut results: HashMap<&str, usize> = HashMap::new();
    let mut place: HashMap<i64, usize> = HashMap::with_capacity(events.len());
    for (i, e) in events.iter().enumerate() {
        if rewound[i] {
            continue;
        }
        place.insert(e.seq, i);
        if e.kind == EventType::ToolResult {
            if let Some(cid) = e.payload["tool_call_id"].as_str() {
                results.insert(cid, i);
            }
        }
    }
    let result_of = |e: &Event| e.payload["tool_call_id"].as_str().and_then(|c| results.get(c).copied());
    let mut rows: Vec<(String, Row)> = vec![];
    // Subagents started together share a row of cards; what they do stays in their panel.
    let mut agents: Vec<String> = vec![];
    let mut agents_key = String::new();
    let flush = |rows: &mut Vec<(String, Row)>, agents: &mut Vec<String>, key: &str| {
        if !agents.is_empty() {
            rows.push((format!("row-{key}"), Row::Agents { key: key.to_string(), calls: std::mem::take(agents) }));
        }
    };
    // Tool calls and thoughts in a row fold into one line; see `activity`.
    let mut run: Vec<(usize, Option<i64>, Option<usize>)> = vec![];
    let fold = |rows: &mut Vec<(String, Row)>, run: &mut Vec<(usize, Option<i64>, Option<usize>)>| {
        if run.is_empty() {
            return;
        }
        if run.len() < 2 || !run.iter().any(|(i, ..)| events[*i].kind == EventType::ToolCall) {
            rows.extend(run.drain(..).map(|(at, next_ts, result)| (format!("row-ev-{}", events[at].seq), Row::Event { at, next_ts, result, editable: false })));
        } else {
            rows.push((format!("row-act-{}", events[run[0].0].seq), Row::Activity(std::mem::take(run))));
        }
    };
    // A message shows where its turn began, or where it was dropped; while it waits, under
    // what the agent is doing now (see `PromptFates`).
    let fates = crate::model::PromptFates::of(events);
    for (i, e) in events.iter().enumerate() {
        if rewound[i] || crate::model::is_child_event(e) || fates.tracked(e) {
            continue;
        }
        let moved = match (fates.begun_by(e), fates.not_sent_by(e)) {
            (Some(p), _) => Some((p, None)),
            (_, Some((p, again))) => Some((p, Some(again && !sess.state.is_terminal()))),
            _ => None,
        };
        if let Some((p, not_sent)) = moved {
            flush(&mut rows, &mut agents, &agents_key);
            fold(&mut rows, &mut run);
            if let Some(&prompt) = place.get(&p.seq) {
                let can_edit = not_sent.is_none() && editable.contains(&p.seq);
                rows.push((format!("row-ev-{}", p.seq), Row::Moved { prompt, not_sent, editable: can_edit }));
            }
            continue;
        }
        if e.kind == EventType::ToolCall && crate::model::is_subagent_call(&e.payload) {
            fold(&mut rows, &mut run);
            if agents.is_empty() {
                agents_key = format!("ev-{}", e.seq);
            }
            agents.push(str_of(&e.payload["tool_call_id"]));
            continue;
        }
        let next_ts = events.get(i + 1).map(|n| n.ts);
        // A memory write keeps its own card, with its Undo in view.
        if matches!(e.kind, EventType::ToolCall | EventType::AgentThought) && !crate::memory::is_write_call(e) {
            flush(&mut rows, &mut agents, &agents_key);
            run.push((i, next_ts, result_of(e)));
            continue;
        }
        if shows(e) {
            flush(&mut rows, &mut agents, &agents_key);
            fold(&mut rows, &mut run);
            if is_failed_state(e) {
                if let Some((key, Row::SessionFailed { at, count })) = rows.last_mut() {
                    if same_failure(&events[*at], e) {
                        *key = format!("row-ev-{}", e.seq);
                        *at = i;
                        *count += 1;
                        continue;
                    }
                }
                rows.push((format!("row-ev-{}", e.seq), Row::SessionFailed { at: i, count: 1 }));
                continue;
            }
            let can_edit = e.kind == EventType::Prompt && editable.contains(&e.seq);
            rows.push((format!("row-ev-{}", e.seq), Row::Event { at: i, next_ts, result: result_of(e), editable: can_edit }));
        }
    }
    flush(&mut rows, &mut agents, &agents_key);
    fold(&mut rows, &mut run);
    // While the session is currently failed, the composer area renders the unified
    // failure card (with repeat count and Resume/Sign In actions), so drop the
    // trailing failure row from the transcript instead of showing it twice.
    if sess.state == SessionState::Failed && matches!(rows.last(), Some((_, Row::SessionFailed { .. }))) {
        rows.pop();
    }
    // Place "Fork from here" dividers after the last visible row at or before each forkable cursor.
    if s.can_fork(sess) {
        let mut cursors: Vec<(i64, String, bool)> = events
            .iter()
            .enumerate()
            .filter(|&(i, e)| !rewound[i] && e.kind == EventType::SessionCursor && e.payload["can_fork"] == true)
            .filter_map(|(_, e)| {
                let cid = e.payload["cursor_id"].as_str()?.to_string();
                let cutoff = e.payload["cutoff_seq"].as_i64().unwrap_or(e.seq);
                let has_cp = e.payload["has_checkpoint"] == true;
                Some((cutoff, cid, has_cp))
            })
            .collect();
        cursors.sort_by_key(|(c, _, _)| *c);
        cursors.dedup_by_key(|(c, _, _)| *c);
        let row_seq = |r: &Row| -> Option<i64> {
            match r {
                Row::Moved { prompt, .. } => events.get(*prompt).map(|e| e.seq),
                Row::Event { at, .. } => events.get(*at).map(|e| e.seq),
                Row::Activity(run) => run.last().and_then(|(at, ..)| events.get(*at)).map(|e| e.seq),
                _ => None,
            }
        };
        for (cutoff, cid, has_cp) in cursors.into_iter().rev() {
            if let Some(pos) = rows.iter().rposition(|(_, r)| row_seq(r).is_some_and(|sq| sq <= cutoff)) {
                rows.insert(pos + 1, (format!("row-fork-{cid}"), Row::ForkPoint { cursor_id: cid, has_checkpoint: has_cp }));
            }
        }
    }
    let live = tr.is_some_and(|t| !t.live.is_empty());
    if live {
        rows.push(("row-live".into(), Row::Live));
    }
    let pending = tr.map(|t| t.pending.as_slice()).unwrap_or(&[]);
    let waiting = fates.waiting();
    let working = matches!(sess.state, SessionState::Running | SessionState::WaitingApproval);
    // Held back, nothing is on its way to the agent unless something was just sent.
    let quiet = if sess.queue_paused && sess.state == SessionState::Idle && pending.is_empty() { None } else { crate::model::quiet_work(sess.state, events, !pending.is_empty()) };
    // The turn's "Working…" stays with the turn: above what waits behind it.
    if let (true, false, Some(label)) = (working, live, quiet) {
        rows.push(("row-working".into(), Row::Working(label)));
    }
    if sess.queue_paused && !waiting.is_empty() {
        rows.push(("row-queue-held".into(), Row::Held(waiting.len())));
    }
    // Queued behind a turn or held back, a message can still be changed or taken back.
    // Otherwise the agent is about to get it, and it looks sent.
    let queued = working || sess.queue_paused;
    for p in &waiting {
        if let Some(&prompt) = place.get(&p.seq) {
            rows.push((format!("row-ev-{}", p.seq), Row::Waiting { prompt, queued }));
        }
    }
    for (i, p) in pending.iter().enumerate() {
        rows.push((format!("row-pending-{}", p.prompt_id), Row::Pending(i)));
    }
    if let (false, false, Some(label)) = (working, live, quiet) {
        rows.push(("row-working".into(), Row::Working(label)));
    }
    if events.is_empty() && pending.is_empty() {
        // The list knows the session has a history before it has come: say it is on its way
        // rather than that there is none.
        rows.push(if sess.last_seq > 0 && s.subscribed.contains(id) { ("row-loading".into(), Row::Loading) } else { ("row-empty".into(), Row::Empty) });
    }
    rows
}

/// What one planned row draws. The plan is of the commit that asked for the row, so its
/// places are good for the events as they are; one that isn't draws nothing.
fn transcript_row(s: &App, id: &str, what: &Row, t: &Theme, k: &Kit) -> El {
    let Some(sess) = s.session(id) else { return el() };
    let tr = s.transcripts.get(id);
    let events: &[Event] = tr.map(|t| t.events.as_slice()).unwrap_or(&[]);
    fn call_id(e: &Event) -> Option<&str> {
        e.payload["tool_call_id"].as_str()
    }
    match what {
        Row::Moved { prompt, not_sent, editable } => {
            let Some(p) = events.get(*prompt) else { return el() };
            let under = not_sent.map(|again| not_sent_line(id, p.seq, again, t));
            prompt_row(s, id, p, under, *editable, t, k).key(format!("ev-{}", p.seq))
        }
        Row::Agents { key, calls } => crate::agents::group(s, id, calls, t).key(key.clone()),
        Row::Activity(run) => {
            let mut results: HashMap<&str, &Event> = HashMap::new();
            let mut steps: Vec<(&Event, Option<i64>)> = vec![];
            for (at, next_ts, result) in run {
                let Some(e) = events.get(*at) else { return el() };
                if let (Some(c), Some(r)) = (call_id(e), result.and_then(|r| events.get(r))) {
                    results.insert(c, r);
                }
                steps.push((e, *next_ts));
            }
            activity(s, sess, &steps, &results, t, k).into_iter().fold(col().w_full().gap(if t.mac() { 16.0 } else { 14.0 }), |c, r| c.child(r))
        }
        Row::Event { at, next_ts, result, editable } => {
            let Some(e) = events.get(*at) else { return el() };
            let mut results: HashMap<&str, &Event> = HashMap::new();
            if let (Some(c), Some(r)) = (call_id(e), result.and_then(|r| events.get(r))) {
                results.insert(c, r);
            }
            event_row(s, sess, e, *next_ts, &results, *editable, t, k).map(|r| r.key(format!("ev-{}", e.seq))).unwrap_or_else(el)
        }
        Row::SessionFailed { at, count } => {
            let Some(e) = events.get(*at) else { return el() };
            failed_event_row(s, sess, e, *count, t).key(format!("ev-{}", e.seq))
        }
        Row::ForkPoint { cursor_id, has_checkpoint } => {
            let sid = id.to_string();
            let cid = cursor_id.clone();
            let help = if *has_checkpoint {
                "Fork a new session from here (can also restore files to this point)"
            } else {
                "Fork a new session with the conversation up to here"
            };
            let line = el().grow(1.0).h(1.0).fill(t.sep);
            let pill = row()
                .key(format!("fork-cursor-{cursor_id}"))
                .gap(5.0)
                .px(8.0)
                .py(2.0)
                .center_y()
                .radius(10.0)
                .role("button")
                .label("Fork from here")
                .help(help)
                .focusable(true)
                .hover(Color::WHITE.alpha(0.08))
                .press(Color::WHITE.alpha(0.14))
                .on_press(move |s: &mut App| s.request_fork(&sid, Some(cid.clone())))
                .child(icon(&ic::BRANCH, 11.0).color(t.text3))
                .child(text("Fork from here").font(TextStyle::new(t.fs_small, 400.0)).color(t.text3));
            row()
                .key(format!("fork-point-{cursor_id}"))
                .w_full()
                .gap(10.0)
                .center_y()
                .opacity(0.65)
                .hover(Color::TRANSPARENT)
                .child(line.clone())
                .child(pill)
                .child(line)
        }
        Row::Live => match tr.map(|t| t.live.as_str()).filter(|l| !l.is_empty()) {
            Some(live) => reply(live, true, text_width("transcript-rows"), t, k).key("live"),
            None => el(),
        },
        Row::Working(label) => working_row(label, t).key("working"),
        Row::Held(n) => held_line(id, *n, t).key("queue-held"),
        Row::Waiting { prompt, queued } => {
            let Some(p) = events.get(*prompt) else { return el() };
            prompt_row(s, id, p, queued.then(|| queued_line(id, p.seq, s.can_prompt(), t)), false, t, k).key(format!("ev-{}", p.seq))
        }
        Row::Pending(i) => match tr.and_then(|t| t.pending.get(*i)) {
            Some(p) => row().w_full().key(format!("pending-{}", p.prompt_id)).child(el().grow(1.0)).child(prompt_column(s, &p.payload, t, k)),
            None => el(),
        },
        Row::Loading => row()
            .key("transcript-loading")
            .gap(8.0)
            .center_y()
            .pt(20.0)
            .child(icon(&ic::SPINNER, 13.0).color(t.text2).looping(rune::LoopSpec::rotation(0.9)))
            .child(t.small("Loading the conversation…")),
        Row::Empty => t.small("No messages yet.").pt(20.0),
    }
}

/// Whether a row can be picked with the keyboard: the messages and the agent's steps, not the
/// lines that only say what state things are in.
fn pickable(what: &Row) -> bool {
    matches!(what, Row::Moved { .. } | Row::Activity(_) | Row::Event { .. } | Row::Waiting { .. })
}

/// The text of a picked row, to copy or to quote: a message as it was written, a step's
/// command and what it printed.
fn row_text(events: &[Event], what: &Row) -> Option<String> {
    let said = |i: usize| events.get(i).and_then(|e| e.payload["text"].as_str()).map(str::to_string);
    let step = |at: usize, result: Option<usize>| {
        let e = events.get(at)?;
        if e.kind != EventType::ToolCall {
            return said(at);
        }
        let name = str_of(&e.payload["name"]);
        let out = result.and_then(|r| events.get(r)).and_then(|r| r.payload["output"].as_str()).unwrap_or("");
        Some(if out.is_empty() { name } else { format!("{name}\n{out}") })
    };
    match what {
        Row::Moved { prompt, .. } | Row::Waiting { prompt, .. } => said(*prompt),
        Row::Event { at, result, .. } => step(*at, *result),
        Row::Activity(run) => Some(run.iter().filter_map(|(at, _, r)| step(*at, *r)).collect::<Vec<_>>().join("\n\n")),
        _ => None,
    }
    .filter(|t| !t.trim().is_empty())
}

/// What `P` pins when a transcript row is picked with the keyboard.
fn row_pin_target(events: &[Event], what: &Row) -> Option<(i64, MessagePinKind, String)> {
    match what {
        Row::Moved { prompt, .. } | Row::Waiting { prompt, .. } => {
            let e = events.get(*prompt)?;
            let txt = e.payload["text"].as_str().unwrap_or("").trim();
            (!txt.is_empty()).then(|| (e.seq, MessagePinKind::Prompt, txt.to_string()))
        }
        Row::Event { at, .. } => {
            let e = events.get(*at)?;
            match e.kind {
                EventType::Prompt => {
                    let txt = e.payload["text"].as_str().unwrap_or("").trim();
                    (!txt.is_empty()).then(|| (e.seq, MessagePinKind::Prompt, txt.to_string()))
                }
                EventType::AgentMessage => {
                    let txt = e.payload["text"].as_str().unwrap_or("").trim();
                    (!txt.is_empty()).then(|| (e.seq, MessagePinKind::Reply, txt.to_string()))
                }
                EventType::DecisionRequested | EventType::DecisionResolved => {
                    let title = e.payload["title"].as_str().unwrap_or("Choice").trim();
                    Some((e.seq, MessagePinKind::Decision, title.to_string()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// What Return opens and closes on a picked row: its steps, its thought, its output.
fn row_toggle(events: &[Event], what: &Row) -> Option<String> {
    match what {
        Row::Activity(run) => run.first().and_then(|(at, ..)| events.get(*at)).map(|e| format!("act-{}", e.seq)),
        Row::Event { at, .. } => events.get(*at).and_then(|e| match e.kind {
            EventType::AgentThought => Some(format!("th-{}", e.seq)),
            EventType::ToolCall => e.payload["tool_call_id"].as_str().map(str::to_string),
            _ => None,
        }),
        _ => None,
    }
}

/// ⌥↑ ⌥↓ (Ctrl+↑ Ctrl+↓): pick the message before or after the picked one, starting from
/// the latest. The picked row is ringed and scrolled into view, and takes the keys
/// [`message_key`] lists; the message box keeps the caret, so typing carries on from there.
pub fn move_message(s: &mut App, next: bool, tx: &mut Tx) {
    let Screen::Session(id) = s.screen.clone() else { return };
    let Some(sess) = s.session(&id) else { return };
    let keys: Vec<String> = plan(s, sess, &id).into_iter().filter(|(_, r)| pickable(r)).map(|(k, _)| k).collect();
    if keys.is_empty() {
        return;
    }
    let at = s.msg_sel.as_ref().and_then(|k| keys.iter().position(|x| x == k));
    let to = match (at, next) {
        (None, _) => keys.len() - 1,
        (Some(i), true) => (i + 1).min(keys.len() - 1),
        (Some(i), false) => i.saturating_sub(1),
    };
    s.msg_sel = Some(keys[to].clone());
    tx.scroll_into_view(keys[to].clone());
}

/// A key while a message is picked: ↑ ↓ move, Return opens or closes its steps, C copies it,
/// R quotes it in the message box, Escape lets go. Anything else lets go too and is typed.
pub fn message_key(s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    if ev.mods != rune::Mods::default() {
        return false;
    }
    let (Some(sel), Screen::Session(id)) = (s.msg_sel.clone(), s.screen.clone()) else { return false };
    let picked = s.session(&id).and_then(|sess| plan(s, sess, &id).into_iter().find(|(k, _)| *k == sel)).map(|(_, r)| r);
    let events: &[Event] = s.transcripts.get(&id).map(|t| t.events.as_slice()).unwrap_or(&[]);
    let letter = |c: char| matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&c.to_string()));
    match &ev.key {
        Key::Escape => s.msg_sel = None,
        Key::Up => move_message(s, false, tx),
        Key::Down => move_message(s, true, tx),
        Key::Enter => {
            if let Some(k) = picked.as_ref().and_then(|r| row_toggle(events, r)) {
                if !s.expanded.remove(&k) {
                    s.expanded.insert(k);
                }
            }
        }
        _ if letter('c') => match picked.as_ref().and_then(|r| row_text(events, r)) {
            Some(text) => {
                tx.copy(text);
                s.notice = Some("Copied".into());
            }
            None => s.notice = Some("Nothing to copy here.".into()),
        },
        _ if letter('r') => {
            if let Some(text) = picked.as_ref().and_then(|r| row_text(events, r)) {
                s.chat_selection = Some(text);
                s.msg_sel = None;
                s.reply_to_selection(tx);
            }
        }
        _ if letter('p') => {
            if let Some((seq, kind, excerpt)) = picked.as_ref().and_then(|r| row_pin_target(events, r)) {
                s.toggle_message_pin(&id, seq, None, kind, None, Some(excerpt));
            } else {
                s.notice = Some("Nothing to pin here.".into());
            }
        }
        // Typing carries on in the message box.
        _ => {
            s.msg_sel = None;
            return false;
        }
    }
    true
}

/// The ring round the row picked with the keyboard, and under it the keys it takes.
fn picked_row(inner: El, toggles: bool, t: &Theme) -> El {
    let mac = t.mac();
    let ring = if mac { rune::Shadow { spread: 3.0, color: t.accent.alpha(0.55), ..Default::default() } } else { rune::Shadow { spread: 2.0, color: t.accent_text.alpha(0.75), ..Default::default() } };
    let hint = |keys: &str, what: &str| row().gap(5.0).center_y().child(crate::palette::keycaps(t, keys)).child(text(what.to_string()).font(t.font_small()).color(t.text3));
    let mut keys = row().key("message-keys").w_full().justify_end().gap(14.0).pt(8.0);
    if toggles {
        keys = keys.child(hint(if mac { "↩" } else { "Enter" }, "Open"));
    }
    keys = keys.child(hint("C", "Copy")).child(hint("P", "Pin")).child(hint("R", "Reply")).child(hint("↑↓", "Move")).child(hint(if mac { "esc" } else { "Esc" }, "Done"));
    col().w_full().child(col().key("message-picked").w_full().radius(t.card_radius).box_shadow(ring).child(inner)).child(keys)
}

/// A transcript row's height before it has been laid out: about a short reply's.
const ROW_ESTIMATE: f32 = 72.0;

pub fn screen(s: &App, id: &str, t: &Theme, k: &Kit) -> El {
    let Some(sess) = s.session(id) else { return el() };
    let gap = if t.mac() { 16.0 } else { 14.0 };
    let rows = std::rc::Rc::new(plan(s, sess, id));
    // The rows' keys change only when this does, so layout needn't ask for each again.
    let version = rune::memo::digest(&rows.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>());
    let (keys, built) = (rows.clone(), rows.clone());
    let (sid, theme, kit) = (id.to_string(), t.clone(), k.clone());
    // Rows are apart by padding inside each: a list that builds only what is near the screen
    // can't space them itself.
    let lines = col()
        .key("transcript-rows")
        .pt(20.0)
        .pb(20.0 - gap)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            ROW_ESTIMATE,
            move |_: &App, i| std::borrow::Cow::Owned(keys.get(i).map(|(k, _)| k.clone()).unwrap_or_default()),
            move |s: &App, i| match built.get(i) {
                Some((key, what)) => {
                    let inner = transcript_row(s, &sid, what, &theme, &kit);
                    let highlighted = key
                        .strip_prefix("row-ev-")
                        .and_then(|n| n.parse::<i64>().ok())
                        .is_some_and(|seq| s.is_event_highlighted(&sid, seq));
                    let inner = if highlighted {
                        let ring = rune::Shadow { spread: 2.0, color: theme.accent.alpha(0.65), ..Default::default() };
                        col()
                            .w_full()
                            .padding(4.0)
                            .radius(theme.card_radius)
                            .fill(theme.accent.alpha(0.08))
                            .box_shadow(ring)
                            .child(inner)
                    } else {
                        inner
                    };
                    let inner = if s.msg_sel.as_deref() == Some(key.as_str()) {
                        let events = s.transcripts.get(&sid).map(|t| t.events.as_slice()).unwrap_or(&[]);
                        picked_row(inner, row_toggle(events, what).is_some(), &theme)
                    } else {
                        inner
                    };
                    col().w_full().pb(gap).child(inner)
                }
                None => el(),
            },
        )
        .virtual_rows_version(version);
    // Selected text there can be replied to: the Reply button floats over it ([`reply_button`]).
    let transcript = col()
        .key("transcript")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        // Messages fade out under the toolbar and the message box, not at a line.
        .scroll_edge_fade(28.0)
        .on_selection_change(|s: &mut App, c: &rune::SelectionChange, _: &mut Tx| s.transcript_selection(c))
        // Where it sits, and where its start is drawn as it scrolls, say when the Top button
        // shows ([`to_top_button`]).
        .on_layout_tx(|s: &mut App, r: [f32; 4], tx: &mut Tx| {
            s.transcript_rect = r;
            tx.live_only();
        })
        .child(el().key(format!("transcript-start-{id}")).w_full().h(0.0).on_layout_tx(|s: &mut App, r: [f32; 4], tx: &mut Tx| s.transcript_start_moved(r[1], tx)))
        // Keyed by the session: another session's rows are other rows, not these moved.
        .child(column(t, lines).key(format!("transcript-of-{id}")));
    // Pending structured choices for this session that don't yet have an inline event in the transcript.
    let mut pending_decisions: Vec<&AgentDecision> = s
        .decisions
        .iter()
        .filter(|d| d.session_id == id)
        .filter(|d| {
            !s.transcripts.get(id).is_some_and(|tr| {
                active_events(&tr.events).into_iter().any(|e| {
                    e.kind == EventType::DecisionRequested
                        && e.payload["decision_id"].as_str() == Some(d.decision_id.as_str())
                })
            })
        })
        .collect();
    pending_decisions.sort_by_key(|d| d.created_at);

    let mut out = col()
        .key("session")
        .w_full()
        .grow(1.0)
        .min_h(0.0);
    if let Some(bar) = crate::pins::pinned_bar(s, id, t) {
        out = out.child(bar.key("session-pinned-slot"));
    }
    out = out.child(transcript);
    if !pending_decisions.is_empty() {
        let mut cards = col().w_full().gap(10.0).pt(8.0);
        for d in pending_decisions {
            cards = cards.child(decision_card(s, d, t));
        }
        out = out.child(column(t, cards).key("session-pending-decisions"));
    }
    out
        .child(composer(s, sess, t).key("session-composer-slot"))
        .child(drop_overlay(s, t).unwrap_or_else(|| el().key("session-drop-slot")))
}

/// Over the chat while files dragged from another app are over the window: they will go
/// with the next message. The window takes the drop ([`crate::view::view`]'s root), so
/// letting go anywhere attaches them; this says so.
fn drop_overlay(s: &App, t: &Theme) -> Option<El> {
    let n = s.drop_over?;
    let mac = t.mac();
    let what = match n {
        0 | 1 => "Drop to attach".to_string(),
        n => format!("Drop to attach {n} files"),
    };
    let card = col()
        .key("drop-card")
        .items_center()
        .gap(6.0)
        .px(28.0)
        .py(20.0)
        .child(icon(&ic::CLIP, 22.0).color(t.accent_text))
        .child(text(what).font(TextStyle::new(t.fs_msg, MEDIUM)).color(t.text))
        .child(t.small("They go with your next message".to_string()));
    let card = t.floating(card.radius(t.card_radius), 3);
    Some(
        col()
            .key("drop-overlay")
            .pin(Some(12.0), Some(12.0), Some(12.0), Some(12.0))
            .center()
            .radius(16.0)
            .fill(t.accent.alpha(0.08))
            .border(if mac { 1.0 } else { 1.5 }, t.accent.alpha(0.55))
            .child(card),
    )
}

// ---------------------------------------------------------------------------
// Composer
// ---------------------------------------------------------------------------

/// Whether `e` is a `session.state` event marking a failure.
fn is_failed_state(e: &Event) -> bool {
    e.kind == EventType::SessionState
        && e.payload.get("forked_from").is_none()
        && e.payload["state"] == "failed"
}

/// Whether two failed `session.state` events describe the same failure.
fn same_failure(a: &Event, b: &Event) -> bool {
    a.payload["reason"] == b.payload["reason"]
        && a.payload["fix"] == b.payload["fix"]
        && a.payload["sign_in"] == b.payload["sign_in"]
}

/// Short human-readable summary of a session failure reason (used by both the
/// session failure card and the sidebar's exception line).
pub(crate) fn failure_summary(reason: &str) -> String {
    describe_session_failure(reason, None, None).summary
}

/// Human-readable summary + optional raw technical details for a session failure.
struct FailureCopy {
    summary: String,
    details: Option<String>,
    raw: String,
}

fn describe_session_failure(reason: &str, agent_error: Option<&str>, stderr: Option<&str>) -> FailureCopy {
    let trimmed = reason.trim();
    let (summary, reason_is_detail) = if trimmed.starts_with("the session's worktree ") && trimmed.contains(" is not usable") {
        ("This session's git worktree is damaged or no longer linked to its repository.".to_string(), true)
    } else if trimmed.starts_with("could not repair the worktree ") {
        ("Could not repair this session's git worktree.".to_string(), true)
    } else if trimmed.starts_with("could not create a worktree ") || trimmed.starts_with("could not re-create the worktree ") {
        ("Could not set up the git worktree for this session.".to_string(), true)
    } else if trimmed.starts_with("workspace folder ") && trimmed.ends_with(" does not exist") {
        ("This session's workspace folder no longer exists on the host.".to_string(), true)
    } else if trimmed.len() > 160 || trimmed.contains('\n') || trimmed.contains(": fatal:") || trimmed.contains(": error:") {
        let head = trimmed
            .lines()
            .next()
            .unwrap_or(trimmed)
            .split(": fatal:")
            .next()
            .unwrap_or(trimmed)
            .trim();
        let headline = if head.chars().count() > 140 {
            let cut: String = head.chars().take(139).collect();
            format!("{}…", cut.trim_end())
        } else {
            head.to_string()
        };
        (headline, true)
    } else {
        (trimmed.to_string(), false)
    };

    let mut detail_parts: Vec<String> = Vec::new();
    if reason_is_detail && !trimmed.is_empty() {
        detail_parts.push(trimmed.to_string());
    }
    if let Some(said) = agent_error.map(str::trim).filter(|x| !x.is_empty() && *x != trimmed) {
        detail_parts.push(said.to_string());
    }
    if let Some(err) = stderr.map(str::trim).filter(|x| !x.is_empty() && *x != trimmed) {
        detail_parts.push(err.to_string());
    }
    let details = (!detail_parts.is_empty()).then(|| clip(&detail_parts.join("\n\n"), 2000));
    let raw = if detail_parts.is_empty() { trimmed.to_string() } else { detail_parts.join("\n\n") };
    FailureCopy { summary, details, raw }
}

/// The latest trailing failure event and how many consecutive identical failures
/// happened at the tail of the session's active log.
fn trailing_failure<'a>(s: &'a App, sess: &Session) -> (Option<&'a Event>, usize) {
    let Some(tr) = s.transcripts.get(&sess.session_id) else { return (None, 0) };
    let active = agenthost_proto::active_events(&tr.events);
    let mut latest: Option<&Event> = None;
    let mut count = 0usize;
    for e in active.into_iter().rev() {
        if !shows(e) {
            continue;
        }
        if is_failed_state(e) {
            match latest {
                None => {
                    latest = Some(e);
                    count = 1;
                }
                Some(first) if same_failure(first, e) => count += 1,
                Some(_) => break,
            }
        } else {
            break;
        }
    }
    (latest, count)
}

/// A compact details box for raw technical error output.
fn failure_details_box(t: &Theme, body: String) -> El {
    col()
        .w_full()
        .px(10.0)
        .py(8.0)
        .radius(6.0)
        .fill(Color::BLACK.alpha(0.22))
        .border(if t.mac() { 0.5 } else { 1.0 }, t.card_border)
        .child(pre(t, body))
}

/// Historical `session.state { state: "failed" }` row in the transcript (when the
/// session later resumed or another distinct event followed).
fn failed_event_row(s: &App, sess: &Session, e: &Event, count: usize, t: &Theme) -> El {
    let mac = t.mac();
    let p = &e.payload;
    let reason = p["reason"].as_str().unwrap_or("The agent stopped unexpectedly.");
    let copy = describe_session_failure(reason, p["agent_error"].as_str(), p["stderr"].as_str());
    let detail_key = format!("ev-fail-detail-{}", e.seq);
    let open = s.expanded.contains(&detail_key);
    let mut title_row = row().gap(6.0).center_y().child(t.strong("Session failed"));
    if count > 1 {
        title_row = title_row.child(t.faint(format!("×{count}")));
    }
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(title_row)
        .child(text(copy.summary).font(t.font_small()).color(t.text2).selectable(true).wrap_anywhere());
    if p["sign_in"] != true {
        if let Some(fix) = p["fix"].as_str().filter(|x| !x.is_empty()) {
            words = words.child(row().gap(6.0).center_y().child(t.faint("Fix:")).child(t.mono_small(fix.to_string()).selectable(true).wrap_anywhere()));
        }
    }
    let mut controls = row().gap(6.0).center_y();
    if copy.details.is_some() {
        let dk = detail_key.clone();
        controls = controls.child(
            t.small_button(if open { "Hide details" } else { "Details" }, move |s: &mut App| {
                if !s.expanded.remove(&dk) {
                    s.expanded.insert(dk.clone());
                }
            })
            .key(format!("ev-fail-details-{}", e.seq)),
        );
    }
    if p["sign_in"] == true {
        let (agent, profile) = (sess.agent, sess.profile_id.clone());
        controls = controls.child(
            t.small_button(&format!("Sign In to {}", s.login_label(sess)), move |s: &mut App| s.sign_in_for(agent, profile.clone()))
                .key(format!("ev-fail-sign-in-{}", e.seq)),
        );
    }
    let raw = copy.raw;
    if !raw.is_empty() {
        controls = controls.child(
            t.icon_action(&ic::COPY, "Copy error", move |s: &mut App, tx: &mut Tx| {
                tx.copy(raw.clone());
                s.notice = Some("Copied error".into());
            })
            .key(format!("ev-fail-copy-{}", e.seq)),
        );
    }
    let top = row().w_full().gap(if mac { 10.0 } else { 12.0 }).center_y().child(icon(&ic::WARN, 16.0).color(t.danger)).child(words).child(controls);
    let mut card = col()
        .w_full()
        .gap(8.0)
        .radius(t.card_radius)
        .px(if mac { 12.0 } else { 14.0 })
        .py(if mac { 9.0 } else { 10.0 })
        .fill(t.danger.alpha(0.08))
        .border(if mac { 0.5 } else { 1.0 }, t.danger.alpha(0.30))
        .child(top);
    if open {
        if let Some(d) = copy.details {
            card = card.child(failure_details_box(t, d));
        }
    }
    card
}

/// Why a failed session failed, when it was for want of a login.
struct LoginFailure {
    /// The login can be signed in from the app.
    sign_in: bool,
    /// The command that signs it in on the host.
    fix: Option<String>,
}

/// The host marks a failure for want of a login with `sign_in` (true when the
/// app can do it, false when only the host can) in the detail of the state event.
fn login_failure(s: &App, sess: &Session) -> Option<LoginFailure> {
    let events = &s.transcripts.get(&sess.session_id)?.events;
    let last = events.iter().rev().find(|e| e.kind == EventType::SessionState)?;
    let p = &last.payload;
    (p["state"] == "failed").then_some(())?;
    Some(LoginFailure { sign_in: p["sign_in"].as_bool()?, fix: p["fix"].as_str().map(String::from) })
}

fn composer(s: &App, sess: &Session, t: &Theme) -> El {
    let mac = t.mac();
    let id = sess.session_id.as_str();
    let mut area = col().key("composer").w_full().gap(8.0).pb(if mac { 14.0 } else { 16.0 });
    if let Some(r) = sess.state_reason.as_ref().filter(|_| !sess.state.is_terminal()) {
        area = area.child(t.faint(r.clone()));
    }
    if sess.archived_at.is_some() {
        return el();
    }
    if sess.state == SessionState::Failed {
        let (last_ev, repeat_count) = trailing_failure(s, sess);
        let reason = sess.state_reason.clone().unwrap_or_else(|| "The agent stopped unexpectedly.".into());
        let agent_error = last_ev.and_then(|e| e.payload["agent_error"].as_str());
        let stderr = last_ev.and_then(|e| e.payload["stderr"].as_str());
        let non_login_fix = last_ev.and_then(|e| e.payload["fix"].as_str()).filter(|x| !x.is_empty());
        // Its login ran out (or was never made): say so, with the way back in.
        let login = login_failure(s, sess);
        let copy = describe_session_failure(&reason, agent_error, stderr);
        let (title, body, details, raw) = match &login {
            Some(l) => {
                let label = s.login_label(sess);
                let next = if s.can_resume(sess) { "then resume this session" } else { "then start the session again" };
                let body = match (l.sign_in, &l.fix) {
                    (true, _) => format!("Its login has expired or was never made. Sign in again, {next}."),
                    (false, Some(fix)) => format!("Its login has expired or was never made. Run `{fix}` on the host, {next}."),
                    (false, None) => format!("Its login has expired or was never made. Sign in on the host, {next}."),
                };
                let extra = agent_error.map(str::trim).filter(|x| !x.is_empty()).map(|x| clip(x, 1200));
                let raw = extra.clone().unwrap_or_else(|| reason.clone());
                (format!("{label} is signed out"), body, extra, raw)
            }
            None => ("The session failed".to_string(), copy.summary, copy.details, copy.raw),
        };
        let detail_key = format!("fail-detail-{id}");
        let open = s.expanded.contains(&detail_key);
        let mut title_row = row().gap(6.0).center_y().child(t.strong(title));
        if repeat_count > 1 {
            title_row = title_row.child(t.faint(format!("· Failed {repeat_count} times")));
        }
        let mut body_col = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(3.0)
            .child(title_row)
            .child(text(body).font(t.font_small()).color(t.text2).selectable(true).wrap_anywhere());
        if login.is_none() {
            if let Some(fix) = non_login_fix {
                body_col = body_col.child(row().gap(6.0).center_y().child(t.faint("Fix:")).child(t.mono_small(fix.to_string()).selectable(true).wrap_anywhere()));
            }
        }
        let mut top_controls = row().gap(6.0).center_y();
        if details.is_some() {
            let dk = detail_key.clone();
            top_controls = top_controls.child(
                t.small_button(if open { "Hide details" } else { "Details" }, move |s: &mut App| {
                    if !s.expanded.remove(&dk) {
                        s.expanded.insert(dk.clone());
                    }
                })
                .key("failed-details-toggle")
                .help("Show or hide technical error details"),
            );
        }
        if !raw.is_empty() {
            top_controls = top_controls.child(
                t.icon_action(&ic::COPY, "Copy error", move |s: &mut App, tx: &mut Tx| {
                    tx.copy(raw.clone());
                    s.notice = Some("Copied error".into());
                })
                .key("failed-copy")
                .help("Copy error details"),
            );
        }
        let header = row().w_full().gap(10.0).center_y().child(icon(&ic::WARN, 16.0).color(t.danger)).child(body_col).child(top_controls);

        let hint = if s.can_resume(sess) {
            format!("Resume to carry on, or start another with {}.", keys(s.look, Cmd::NewSession))
        } else {
            format!("Start another session with {}.", keys(s.look, Cmd::NewSession))
        };
        let mut footer = row().w_full().gap(8.0).center_y().child(t.faint(hint).grow(1.0).min_w(0.0));
        if login.is_some_and(|l| l.sign_in) {
            let (agent, profile) = (sess.agent, sess.profile_id.clone());
            footer = footer.child(
                t.small_button("Sign In", move |s: &mut App| s.sign_in_for(agent, profile.clone()))
                    .key("failed-sign-in")
                    .help("Sign this agent in again from here"),
            );
        }
        if s.can_resume(sess) {
            let sid = id.to_string();
            footer = footer.child(
                t.small_button("Resume", move |s| s.resume_session(&sid))
                    .key("resume")
                    .help("Start its agent again with this conversation"),
            );
        }

        let mut card = col()
            .key("failed-reason")
            .w_full()
            .gap(10.0)
            .px(14.0)
            .py(12.0)
            .radius(t.card_radius)
            .fill(t.danger.alpha(0.08))
            .border(if mac { 0.5 } else { 1.0 }, t.danger.alpha(0.32))
            .child(header);
        if open {
            if let Some(d) = details {
                card = card.child(failure_details_box(t, d));
            }
        }
        card = card.child(el().w_full().h(1.0).fill(t.danger.alpha(0.16))).child(footer);
        return column(t, area.child(card));
    }
    if sess.state.is_terminal() {
        let mut line = row().w_full().justify_center().center_y().gap(10.0).py(12.0);
        if s.can_resume(sess) {
            let sid = id.to_string();
            line = line
                .child(t.small(format!("This session has ended. Resume it to carry on, or start another with {}.", keys(s.look, Cmd::NewSession))))
                .child(t.small_button("Resume", move |s| s.resume_session(&sid)).key("resume").help("Start its agent again with this conversation"));
        } else {
            line = line.child(t.small(format!("This session has ended. Start another with {}.", keys(s.look, Cmd::NewSession))));
        }
        return column(t, area.child(line));
    }
    if let Some(v) = voice_offer(s, t) {
        area = area.child(v);
    }
    let agent = sess.agent.display_name();
    let input = rune::text_input(&s.prompt, TextStyle::new(t.fs_msg, 400.0).lh((t.fs_msg * 1.45).round()))
        .key("prompt")
        // A pasted word too long for the line wraps inside it, as it will once sent.
        .wrap_anywhere()
        .label(format!("Message to {agent}"))
        .w_full()
        .color(t.text)
        .placeholder(if matches!(s.mic, Mic::Recording(_)) { "Listening…".to_string() } else { format!("Reply to {agent}…") }, if mac { t.text3 } else { t.text2 })
        // Markdown shows as you type it, its marks dimmed; the text itself is untouched.
        .spans(live_spans(&s.prompt.text, t))
        .caret(t.text, t.accent.alpha(0.35))
        // Focused with the caret below what the box shows (a long message), it scrolls to it.
        .reveal_caret_on_focus(true)
        .on_edit(|s: &mut App| &mut s.prompt)
        .on_submit(|s: &mut App, _: &mut Tx| s.send_prompt())
        // ⌘V / Ctrl+V: copied files and images become attachments; text pastes as text.
        .on_input_paste(|s: &mut App, content: &rune::ClipboardContent, _: &mut Tx| s.host_has_media() && s.paste_into_composer(content))
        // Window shortcuts that a field would otherwise type (Alt+A on Linux).
        .on_input_key(|s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| {
            // A message picked with the keyboard takes the keys that act on it first.
            if s.msg_sel.is_some() && message_key(s, ev, tx) {
                return true;
            }
            // ↑ in an empty composer brings back your last message to edit.
            if ev.key == rune::Key::Up && ev.mods == rune::Mods::default() && s.prompt.text.is_empty() {
                return s.recall_last_prompt();
            }
            // Escape throws away a dictation in progress.
            if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && matches!(s.mic, Mic::Recording(_)) {
                s.mic_cancel();
                return true;
            }
            // ⇧Tab steps through Ask, Ask less and Run everything.
            if ev.key == rune::Key::Tab && ev.mods == (rune::Mods { shift: true, ..Default::default() }) && s.slash_list().is_empty() {
                if let Some(sess) = s.current().filter(|x| App::can_set_approval_mode(x)) {
                    let (sid, next) = (sess.session_id.clone(), App::next_approval_mode(sess.approval_mode));
                    s.set_approval_mode(&sid, next, false);
                    return true;
                }
            }
            // The slash menu: the arrows pick, Tab and Return write the command, Escape closes it.
            if ev.mods == rune::Mods::default() && s.slash_key(&ev.key, tx) {
                return true;
            }
            // Escape closes the agent panel, or exits prompt edit mode.
            if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && s.agent_visible() && s.menu.is_none() {
                s.close_agent();
                return true;
            }
            if ev.key == rune::Key::Escape
                && ev.mods == rune::Mods::default()
                && s.editing_prompt.as_ref().is_some_and(|e| matches!(&s.screen, Screen::Session(cur) if cur == &e.session_id))
                && s.menu.is_none()
            {
                s.cancel_edit_prompt();
                return true;
            }
            (ev.mods.alt || ev.mods.cmd || ev.mods.ctrl || ev.mods.logo) && crate::commands::on_key(s, ev, tx)
        });
    // One rounded container: files, the text, then the controls. Where the work lands (the
    // workspace and branch) is the header's subtitle, not the composer's.
    // The whole box is the text field, as Rune's `textbox` role makes it: a press anywhere on it
    // that no control takes (its padding, the gaps between the buttons) focuses the message as
    // the button goes down, with the caret at the nearer end and the text pointer over it.
    // Raised off the window: a solid surface with a hairline ring, lit along its top edge.
    let editing = s.editing_prompt.as_ref().is_some_and(|e| e.session_id == id);
    let boxc = col()
        .key("composer-box")
        .w_full()
        .radius(14.0)
        .role("textbox")
        .fill(rune::color::hex("#303034").unwrap_or(Color::BLACK).alpha(0.92))
        .border(
            if mac { 0.5 } else { 1.0 },
            if editing { t.accent.alpha(0.55) } else { Color::WHITE.alpha(if mac { 0.15 } else { 0.08 }) },
        );
    let mut boxc = t.elevate(boxc, 2);
    let pad_x = if mac { 14.0 } else { 16.0 };
    let chips = file_chips(s, id, t);
    let text_top = match (chips.is_some(), mac) {
        (true, true) => 8.0,
        (true, false) => 10.0,
        (false, true) => 12.0,
        (false, false) => 14.0,
    };
    if let Some(chips) = chips {
        boxc = boxc.child(chips.px(pad_x - 4.0));
    }
    boxc = boxc.child(col().w_full().px(pad_x).pt(text_top).pb(if mac { 2.0 } else { 4.0 }).child(rune::auto_grow(input, 1, 8)));
    let chip = model_chip(s, sess, t);
    // Without a model chip the shortcut hint has the room.
    let hint = if matches!(s.mic, Mic::Recording(_)) {
        if mac { "↩ Send · esc Discard" } else { "Enter to send · Esc to discard" }
    } else if chip.is_some() {
        ""
    } else if mac {
        "↩ Send · ⇧↩ New line"
    } else {
        "Enter to send · Shift+Enter for a new line"
    };
    let actions = row()
        .w_full()
        .gap(if mac { 2.0 } else { 4.0 })
        .px(if mac { 8.0 } else { 10.0 })
        .pt(4.0)
        .pb(if mac { 8.0 } else { 10.0 })
        .center_y()
        .child(if s.host_has_media() { media_controls(s, t) } else { row() })
        .child(approval_chip(s, sess, t).unwrap_or_else(row))
        .child(el().grow(1.0))
        .child(text(hint.to_string()).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(if mac { t.text3 } else { t.text2 }).mr(10.0))
        .child(chip.unwrap_or_else(row))
        .child(send_button(s, sess, t));
    if let Some(sug) = slash_menu(s, t) {
        area = area.child(sug);
    }
    if let Some(p) = crate::agents::running_pill(s, id, t) {
        area = area.child(p);
    }
    if editing {
        let bar = row()
            .key("edit-prompt-bar")
            .w_full()
            .px(pad_x)
            .py(if mac { 6.0 } else { 8.0 })
            .gap(8.0)
            .center_y()
            .radius(10.0)
            .fill(t.accent.alpha(0.12))
            .border(if mac { 0.5 } else { 1.0 }, t.accent.alpha(0.35))
            .child(icon(&ic::PENCIL, 12.0).color(t.accent_text))
            .child(text("Editing message").font(TextStyle::new(if mac { 11.5 } else { 12.5 }, MEDIUM)).color(t.accent_text))
            .child(text("Rewinds conversation to this point").font(TextStyle::new(if mac { 11.0 } else { 12.0 }, 400.0)).color(t.text3))
            .child(el().grow(1.0))
            .child(t.small_button("Cancel", |s| s.cancel_edit_prompt()).key("cancel-edit-prompt"));
        area = area.child(bar);
    }
    let area = area.child(boxc.child(actions));
    column(t, area)
}

/// Whether the session can take a setting now (not starting, not over).
fn config_ready(sess: &Session) -> bool {
    !matches!(sess.state, SessionState::Created | SessionState::Starting) && !sess.state.is_terminal()
}

/// The circular send button: high contrast, dimmed with nothing to send. While the agent
/// works and there's nothing to send it stops the turn instead.
fn send_button(s: &App, sess: &Session, t: &Theme) -> El {
    let mac = t.mac();
    let id = sess.session_id.as_str();
    let uploading = s.files.get(id).is_some_and(|f| f.iter().any(|f| matches!(f.state, FileState::Uploading)));
    let has_files = s.files.get(id).is_some_and(|f| !f.is_empty());
    // While dictating there is something to send: the words still coming.
    let empty = s.prompt.text.trim().is_empty() && !has_files && matches!(s.mic, Mic::Idle);
    let editing = s.editing_prompt.as_ref().is_some_and(|e| e.session_id == id);
    let working = matches!(sess.state, SessionState::Running | SessionState::WaitingApproval);
    let size = if mac { 28.0 } else { 34.0 };
    let b = row().key("send").size(size, size).radius(size / 2.0).center().role("button").focusable(true);
    if working && empty && !editing {
        return b
            .label("Stop the Turn")
            .help(format!("Stop the Turn ({})", keys(s.look, Cmd::Stop)))
            .fill(t.text)
            .hover(Color::BLACK.alpha(0.12))
            .on_press(|s: &mut App, tx: &mut Tx| run(s, Cmd::Stop, tx))
            .child(icon(&ic::STOP_SM, if mac { 10.0 } else { 11.0 }).color(t.content));
    }
    let dim = empty || uploading;
    b.label("Send")
        .shortcut_hint(keys(s.look, Cmd::Send))
        .help(format!("Send ({})", keys(s.look, Cmd::Send)))
        .fill(if dim { Color::WHITE.alpha(if mac { 0.16 } else { 0.18 }) } else { t.text })
        .hover(Color::BLACK.alpha(0.12))
        .on_press(|s: &mut App| s.send_prompt())
        .child(icon(&ic::SEND, if mac { 12.0 } else { 14.0 }).color(if dim { Color::WHITE.alpha(0.45) } else { t.content }))
}

/// How many commands the slash menu shows at once: more scroll.
pub const SLASH_ROWS: usize = 8;

/// The commands for what is typed after "/" (`/btw`, the agent's own, the session's skills),
/// over the composer. No taller than [`SLASH_ROWS`] rows: a longer list scrolls, and the arrow
/// keys keep the picked command in view.
fn slash_menu(s: &App, t: &Theme) -> Option<El> {
    let list = s.slash_list();
    if list.is_empty() {
        return None;
    }
    let mac = t.mac();
    let picked = s.slash_picked(list.len());
    let row_h = if mac { 28.0 } else { 36.0 };
    // In a window too short for eight rows the list is as tall as the room over the composer.
    let mut rows = col().key("slash-list").w_full().max_h(row_h * SLASH_ROWS as f32).shrink().min_h(0.0).scroll(ScrollSpec { stick_bottom: false });
    for (i, item) in list.iter().enumerate() {
        let on = i == picked;
        let cmd = item.cmd.clone();
        let label = if item.what.is_empty() { cmd.clone() } else { format!("{cmd}: {}", item.what) };
        rows = rows.child(
            row()
                .key(crate::model::slash_key_of(&cmd))
                .w_full()
                .h(row_h)
                
                .px(if mac { 8.0 } else { 10.0 })
                .gap(10.0)
                .center_y()
                .radius(t.row_radius)
                .role("option")
                .checked(on)
                .label(label)
                .fill(if on { if mac { t.accent } else { Color::WHITE.alpha(0.08) } } else { Color::TRANSPARENT })
                .hover(Color::WHITE.alpha(0.05))
                .on_press(move |s: &mut App| {
                    s.prompt.replace_text(format!("{cmd} "));
                    s.prompt.focused = true;
                })
                .child(text(item.cmd.clone()).font(TextStyle::new(t.fs, MEDIUM).mono()).color(if on && mac { Color::WHITE } else { t.text }))
                .child(text(item.what.clone()).font(t.font_small()).color(if on && mac { Color::WHITE.alpha(0.8) } else { t.text2 }).truncate().shrink())
                .child(el().grow(1.0))
                .child(text(if !on { "" } else if mac { "⇥" } else { "Tab" }).font(t.font_small()).color(if mac { Color::WHITE.alpha(0.7) } else { t.text3 })),
        );
    }
    let mut c = col().key("slash-menu").w(if mac { 480.0 } else { 520.0 }).padding(if mac { 5.0 } else { 6.0 }).radius(t.box_radius).role("listbox").label("Commands");
    c = if mac { c.fill(rune::color::hex("#2c2c2e").unwrap_or(Color::BLACK)).border(0.5, Color::WHITE.alpha(0.12)).shadow(6.0, 20.0, Color::BLACK.alpha(0.4)) } else { c.fill(rune::color::hex("#36363a").unwrap_or(Color::BLACK)).shadow(6.0, 20.0, Color::BLACK.alpha(0.4)) };
    // It floats over the conversation, which stays where it is as the list grows and narrows.
    Some(c.child(rows).anchored_fit("composer-box", rune::Side::Top, rune::Align::Start, 8.0).raise())
}

/// The name of a setting's current value.
fn current_name(o: &SessionConfigOption) -> String {
    o.options.iter().find(|v| v.value == o.current_value).map(|v| v.name.clone()).unwrap_or_else(|| o.current_value.clone())
}

/// The chip's short name for a model: "Default (recommended)" is "Default". The popover
/// keeps the full name and description.
pub fn chip_label(name: &str) -> String {
    let n = name.trim();
    if let Some(open) = n.strip_suffix(')').and_then(|rest| rest.rfind('(')) {
        let head = n[..open].trim_end();
        if !head.is_empty() {
            return head.to_string();
        }
    }
    n.to_string()
}

/// The agent's mark for the chip, monochrome, as the reference's model glyph: its logo, or its
/// letter in a square.
fn agent_mark(agent: AgentKind, size: f32, ink: Color) -> El {
    if let Some(logo) = ic::agent_logo(agent) {
        return icon(logo, size).color(ink);
    }
    let letter = agent.display_name().chars().next().unwrap_or('?').to_ascii_uppercase();
    row()
        .size(size, size)
        .center()
        .radius((size * 0.28).round())
        .border(1.0, ink.alpha(0.8))
        .child(text(letter.to_string()).font(TextStyle::new((size * 0.6).round(), MEDIUM)).color(ink))
}

/// What a mode is called, and what it lets run.
pub fn approval_mode_text(mode: ApprovalMode) -> (&'static str, &'static str) {
    match mode {
        ApprovalMode::Ask => ("Ask", "Every command, install and push asks"),
        ApprovalMode::AskLess => ("Ask less", "Pushes, PRs and your allowed commands run"),
        ApprovalMode::RunEverything => ("Run everything", "Only force-push, logins and secrets ask"),
    }
}

/// The composer's approval-mode control, between the mic and the model: a grey shield in Ask
/// (with a dot in Ask less), an orange "Run everything" chip when nothing asks. It opens the
/// mode menu; ⇧Tab steps through the modes. None for automations' runs.
fn approval_chip(s: &App, sess: &Session, t: &Theme) -> Option<El> {
    if !App::can_set_approval_mode(sess) {
        return None;
    }
    let mac = t.mac();
    let open = s.menu == Some(Menu::Approval);
    let (name, _) = approval_mode_text(sess.approval_mode);
    let cycle = if mac { "⇧Tab" } else { "Shift+Tab" };
    let b = row()
        .key("approval-chip")
        .h(if mac { 26.0 } else { 32.0 })
        .center_y()
        .radius(t.btn_radius)
        .role("button")
        .label(format!("When the agent needs your OK: {name}"))
        .expanded(open)
        .focusable(true)
        .on_press(|s: &mut App| {
            s.menu = if s.menu == Some(Menu::Approval) { None } else { Some(Menu::Approval) };
        });
    let b = match sess.approval_mode {
        ApprovalMode::RunEverything => b
            .help(format!("Runs everything without asking ({cycle} to change)"))
            .px(if mac { 8.0 } else { 10.0 })
            .gap(if mac { 5.0 } else { 6.0 })
            .ml(if mac { 2.0 } else { 4.0 })
            .fill(t.warn.alpha(if open { 0.24 } else { 0.16 }))
            .hover(t.warn.alpha(0.22))
            .press(t.warn.alpha(0.28))
            .child(icon(&ic::BOLT, if mac { 11.0 } else { 12.0 }).color(t.warn))
            .child(text(name.to_string()).font(TextStyle::new(if mac { 12.5 } else { 13.5 }, MEDIUM)).color(t.warn))
            .child(icon(&ic::CHEVRON_D, if mac { 8.0 } else { 9.0 }).color(t.warn)),
        mode => {
            let size = if mac { 28.0 } else { 34.0 };
            let help = if mode == ApprovalMode::AskLess { "Asks less: pushes and PRs run" } else { "Asks before running" };
            b.help(format!("{help} ({cycle})"))
                .w(size)
                .justify_center()
                .fill(if open { Color::WHITE.alpha(0.12) } else { Color::TRANSPARENT })
                .hover(Color::WHITE.alpha(0.08))
                .press(Color::WHITE.alpha(0.14))
                .child(icon(if mode == ApprovalMode::AskLess { &ic::SHIELD_DOT } else { &ic::SHIELD }, if mac { 14.0 } else { 16.0 }).color(if open { t.text } else { t.text2 }))
        }
    };
    Some(b)
}

/// The approval-mode menu over its chip: the three modes, each with what it lets run.
pub fn approval_popover(_s: &App, sess: &Session, t: &Theme) -> Vec<El> {
    let mac = t.mac();
    let mut list = col().key("approval-list").w_full().gap(if mac { 0.0 } else { 2.0 }).role("listbox").label("When the agent needs your OK").focus_group();
    for mode in [ApprovalMode::Ask, ApprovalMode::AskLess, ApprovalMode::RunEverything] {
        let on = sess.approval_mode == mode;
        let (name, what) = approval_mode_text(mode);
        let sid = sess.session_id.clone();
        let mut title = row().gap(6.0).center_y().child(text(name.to_string()).font(TextStyle::new(if mac { 13.0 } else { 14.5 }, 400.0)).color(t.text));
        if mode == ApprovalMode::RunEverything {
            title = title.child(icon(&ic::BOLT, if mac { 10.0 } else { 11.0 }).color(t.warn));
        }
        let names = col().grow(1.0).min_w(0.0).gap(1.0).child(title).child(text(what.to_string()).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2).truncate());
        list = list.child(
            row()
                .key(format!("approval-{}", approval_mode_text(mode).0.to_lowercase().replace(' ', "-")))
                .w_full()
                .min_h(if mac { 36.0 } else { 44.0 })
                .px(if mac { 8.0 } else { 10.0 })
                .py(if mac { 4.0 } else { 5.0 })
                .gap(10.0)
                .center_y()
                .radius(t.row_radius)
                .role("option")
                .checked(on)
                .label(format!("{name}: {what}"))
                .focusable(true)
                .hover(Color::WHITE.alpha(if mac { 0.07 } else { 0.08 }))
                .press(Color::WHITE.alpha(0.12))
                .on_press(move |s: &mut App| s.set_approval_mode(&sid, mode, false))
                .child(if on { icon(&ic::CHECK, 14.0).color(t.accent) } else { el().size(14.0, 14.0) })
                .child(names),
        );
    }
    let head = text("When the agent needs your OK").font(TextStyle::new(if mac { 11.0 } else { 12.5 }, MEDIUM)).color(if mac { t.text3 } else { t.text2 }).px(if mac { 8.0 } else { 10.0 });
    let foot = text(if mac { "⇧Tab steps through these" } else { "Shift+Tab steps through these" }).font(TextStyle::new(if mac { 11.0 } else { 12.0 }, 400.0)).color(t.text3).px(if mac { 8.0 } else { 10.0 });
    let mut c = col().key("approval-menu").w(if mac { 320.0 } else { 340.0 }).padding(6.0).gap(if mac { 4.0 } else { 6.0 }).radius(t.box_radius).role("dialog").label("When the agent needs your OK").child(head).child(list).child(foot);
    c = c.fill(t.float_fill).backdrop_blur(24.0).shadow(2.0, 6.0, Color::BLACK.alpha(0.35)).shadow(12.0, 32.0, Color::BLACK.alpha(0.45));
    c = if mac { c.border(0.5, Color::WHITE.alpha(0.16)) } else { c.border(1.0, Color::BLACK.alpha(0.6)) };
    vec![c.anchored_fit("approval-chip", rune::Side::Top, rune::Align::Start, 8.0).raise()]
}

/// The one-time warning before the first Run everything on this host.
pub fn confirm_run_everything(s: &App, t: &Theme) -> Option<El> {
    let id = s.confirm_run_everything.clone()?;
    let mac = t.mac();
    let agent = s.session(&id).map(|x| x.agent.display_name().to_string()).unwrap_or_else(|| "The agent".into());
    let title = "Run everything without asking?".to_string();
    let cancel = |s: &mut App| s.confirm_run_everything = None;
    let go = t.button("Run Everything", Btn::Destructive, None, move |s| s.set_approval_mode(&id, ApprovalMode::RunEverything, true)).key("confirm-run-everything").default_button();
    let buttons = row().w_full().gap(8.0).child(el().grow(1.0)).child(t.button("Cancel", Btn::Default, None, cancel).key("cancel-run-everything")).child(go);
    let mut panel = col()
        .key("run-everything-alert")
        .role("alertdialog")
        .label(title.clone())
        .w(if mac { 360.0 } else { 400.0 })
        .gap(if mac { 12.0 } else { 16.0 })
        .padding(if mac { 20.0 } else { 24.0 })
        .fill(t.float_fill)
        .backdrop_blur(30.0)
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.35)).shadow(24.0, 64.0, Color::BLACK.alpha(0.55)).box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .modal(true, cancel)
        .child(row().size(40.0, 40.0).radius(10.0).center().fill(t.warn.alpha(0.18)).child(icon(&ic::BOLT, 20.0).color(t.warn)))
        .child(text(title).font(TextStyle::new(if mac { 13.0 } else { 16.0 }, MEDIUM)).color(t.text).wrap_anywhere())
        .child(t.small(format!("{agent} can run any command, install tools and push as you, outside the sandbox, with your logins. A web page or file it reads could tell it to do something you didn't want.")).wrap_anywhere())
        .child(t.small("Force-push, logins and secrets still ask. You won't see this again on this computer.").wrap_anywhere())
        .child(buttons);
    panel = if mac { panel.radius(t.dialog_radius).border(0.5, Color::WHITE.alpha(0.18)) } else { panel.radius(t.dialog_radius).border(1.0, Color::BLACK.alpha(0.6)) };
    Some(crate::sheet::scrim("confirm-run-everything-layer", 0.32, cancel).center().child(panel))
}

/// Choice dialog shown when forking a session that has uncommitted changes or
/// an earlier-message file checkpoint.
pub fn confirm_fork(s: &App, t: &Theme) -> Option<El> {
    let fc = s.confirm_fork.clone()?;
    let mac = t.mac();
    let cancel = |s: &mut App| s.confirm_fork = None;
    let dirty_total = fc.preview.uncommitted_files + fc.preview.untracked_files;
    let dirty_desc = match (fc.preview.uncommitted_files, fc.preview.untracked_files) {
        (0, 0) => String::new(),
        (m, 0) => format!("{m} uncommitted change{}", if m == 1 { "" } else { "s" }),
        (0, u) => format!("{u} untracked file{}", if u == 1 { "" } else { "s" }),
        (m, u) => format!("{m} uncommitted change{} and {u} untracked file{}", if m == 1 { "" } else { "s" }, if u == 1 { "" } else { "s" }),
    };

    let (title, body) = if fc.preview.has_checkpoint {
        let extra = if dirty_total > 0 {
            format!(" The session currently also has {dirty_desc}.")
        } else {
            String::new()
        };
        (
            "Fork from this point".to_string(),
            format!("Choose which workspace files the forked branch should start with.{extra}"),
        )
    } else {
        let branch = fc.preview.branch.as_deref().unwrap_or("this session's branch");
        let earlier = if fc.cursor_id.is_some() {
            " Conversation context will branch from the chosen message; workspace files start from the current branch."
        } else {
            ""
        };
        (
            "Include uncommitted changes?".to_string(),
            format!("{branch} has {dirty_desc}.{earlier}"),
        )
    };

    let mut actions = col().w_full().gap(8.0);
    if fc.preview.has_checkpoint {
        let (sid, cid) = (fc.session_id.clone(), fc.cursor_id.clone());
        actions = actions.child(
            t.button("Restore Files from This Point", Btn::Primary, None, move |s| {
                s.execute_fork(&sid, cid.clone(), ForkFilesMode::Checkpoint);
            })
            .key("fork-checkpoint")
            .w_full()
            .default_button(),
        );
        if dirty_total > 0 {
            let (sid1, cid1) = (fc.session_id.clone(), fc.cursor_id.clone());
            let (sid2, cid2) = (fc.session_id.clone(), fc.cursor_id.clone());
            actions = actions
                .child(
                    t.button("Keep Current Uncommitted Changes", Btn::Default, None, move |s| {
                        s.execute_fork(&sid1, cid1.clone(), ForkFilesMode::IncludeUncommitted);
                    })
                    .key("fork-include-uncommitted")
                    .w_full(),
                )
                .child(
                    t.button("Branch from Current Last Commit", Btn::Default, None, move |s| {
                        s.execute_fork(&sid2, cid2.clone(), ForkFilesMode::LastCommit);
                    })
                    .key("fork-last-commit")
                    .w_full(),
                );
        } else {
            let (sid, cid) = (fc.session_id.clone(), fc.cursor_id.clone());
            actions = actions.child(
                t.button("Keep Current Branch Files", Btn::Default, None, move |s| {
                    s.execute_fork(&sid, cid.clone(), ForkFilesMode::LastCommit);
                })
                .key("fork-last-commit")
                .w_full(),
            );
        }
    } else {
        let (sid1, cid1) = (fc.session_id.clone(), fc.cursor_id.clone());
        let (sid2, cid2) = (fc.session_id.clone(), fc.cursor_id.clone());
        actions = actions
            .child(
                t.button("Include Uncommitted Changes", Btn::Primary, None, move |s| {
                    s.execute_fork(&sid1, cid1.clone(), ForkFilesMode::IncludeUncommitted);
                })
                .key("fork-include-uncommitted")
                .w_full()
                .default_button(),
            )
            .child(
                t.button("Branch from Last Commit", Btn::Default, None, move |s| {
                    s.execute_fork(&sid2, cid2.clone(), ForkFilesMode::LastCommit);
                })
                .key("fork-last-commit")
                .w_full(),
            );
    }
    actions = actions.child(t.button("Cancel", Btn::Default, None, cancel).key("cancel-fork").w_full());

    let mut panel = col()
        .key("fork-confirm-alert")
        .role("alertdialog")
        .label(title.clone())
        .w(if mac { 360.0 } else { 400.0 })
        .gap(if mac { 12.0 } else { 16.0 })
        .padding(if mac { 20.0 } else { 24.0 })
        .fill(t.float_fill)
        .backdrop_blur(30.0)
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.35))
        .shadow(24.0, 64.0, Color::BLACK.alpha(0.55))
        .box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .modal(true, cancel)
        .child(row().size(40.0, 40.0).radius(10.0).center().fill(t.accent.alpha(0.18)).child(icon(&ic::BRANCH, 18.0).color(t.accent_text)))
        .child(text(title).font(TextStyle::new(if mac { 13.0 } else { 16.0 }, MEDIUM)).color(t.text).wrap_anywhere())
        .child(t.small(body).wrap_anywhere())
        .child(actions);
    panel = if mac { panel.radius(t.dialog_radius).border(0.5, Color::WHITE.alpha(0.18)) } else { panel.radius(t.dialog_radius).border(1.0, Color::BLACK.alpha(0.6)) };
    Some(crate::sheet::scrim("confirm-fork-layer", 0.32, cancel).center().child(panel))
}

/// Choice dialog shown when submitting a prompt edit and workspace files
/// changed since that prompt's pre-turn git checkpoint.
pub fn confirm_edit(s: &App, t: &Theme) -> Option<El> {
    let ec = s.confirm_edit.clone()?;
    let mac = t.mac();
    let cancel = |s: &mut App| s.confirm_edit = None;
    let title = "Revert file changes?".to_string();
    let body = if ec.preview.changed_files > 0 {
        let n = ec.preview.changed_files;
        format!(
            "{n} file{} changed after this message. Revert workspace files back to before this message, or keep your current files?",
            if n == 1 { "" } else { "s" }
        )
    } else {
        "The branch changed after this message. Revert workspace files back to before this message, or keep your current files?".to_string()
    };

    let (sid1, seq1, pid1, txt1, att1) = (
        ec.session_id.clone(),
        ec.prompt_seq,
        ec.prompt_id.clone(),
        ec.text.clone(),
        ec.attachments.clone(),
    );
    let (sid2, seq2, pid2, txt2, att2) = (
        ec.session_id.clone(),
        ec.prompt_seq,
        ec.prompt_id.clone(),
        ec.text.clone(),
        ec.attachments.clone(),
    );
    let actions = col()
        .w_full()
        .gap(8.0)
        .child(
            t.button("Revert Files & Resend", Btn::Primary, None, move |s| {
                s.execute_edit_prompt(&sid1, seq1, pid1.clone(), txt1.clone(), att1.clone(), true);
            })
            .key("edit-revert-files")
            .w_full()
            .default_button(),
        )
        .child(
            t.button("Keep Current Files & Resend", Btn::Default, None, move |s| {
                s.execute_edit_prompt(&sid2, seq2, pid2.clone(), txt2.clone(), att2.clone(), false);
            })
            .key("edit-keep-files")
            .w_full(),
        )
        .child(t.button("Cancel", Btn::Default, None, cancel).key("cancel-edit-confirm").w_full());

    let mut panel = col()
        .key("edit-confirm-alert")
        .role("alertdialog")
        .label(title.clone())
        .w(if mac { 360.0 } else { 400.0 })
        .gap(if mac { 12.0 } else { 16.0 })
        .padding(if mac { 20.0 } else { 24.0 })
        .fill(t.float_fill)
        .backdrop_blur(30.0)
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.35))
        .shadow(24.0, 64.0, Color::BLACK.alpha(0.55))
        .box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .modal(true, cancel)
        .child(row().size(40.0, 40.0).radius(10.0).center().fill(t.accent.alpha(0.18)).child(icon(&ic::PENCIL, 18.0).color(t.accent_text)))
        .child(text(title).font(TextStyle::new(if mac { 13.0 } else { 16.0 }, MEDIUM)).color(t.text).wrap_anywhere())
        .child(t.small(body).wrap_anywhere())
        .child(actions);
    panel = if mac { panel.radius(t.dialog_radius).border(0.5, Color::WHITE.alpha(0.18)) } else { panel.radius(t.dialog_radius).border(1.0, Color::BLACK.alpha(0.6)) };
    Some(crate::sheet::scrim("confirm-edit-layer", 0.32, cancel).center().child(panel))
}

/// The composer's model chip: the agent's mark, the model, a bolt with fast mode on. It opens
/// the model popover; None when the session reports none of those settings.
fn model_chip(s: &App, sess: &Session, t: &Theme) -> Option<El> {
    if !App::has_model_settings(sess) {
        return None;
    }
    let mac = t.mac();
    let model = App::config_option(sess, "model");
    let effort = App::config_option(sess, "thought_level");
    let fast = App::fast_option(sess);
    let fast_on = fast.is_some_and(App::is_fast_on);
    let name = model
        .or(effort)
        .map(current_name)
        .or_else(|| fast.map(|_| "Fast mode".into()))
        .or_else(|| App::toggle_options(sess).first().map(|o| o.name.clone()))
        .unwrap_or_else(|| "Model".into());
    let ready = config_ready(sess);
    let open = s.menu == Some(Menu::Model);
    let ink = if !ready { t.text3 } else if open { t.text } else { t.text2 };
    let mut what = vec![name.clone()];
    if let Some(e) = effort.filter(|_| model.is_some()) {
        what.push(format!("{} effort", current_name(e)));
    }
    if fast_on {
        what.push("fast mode".into());
    }
    let mut b = row()
        .key("model-chip")
        .h(if mac { 26.0 } else { 32.0 })
        .px(if mac { 8.0 } else { 10.0 })
        .mr(if mac { 6.0 } else { 8.0 })
        .gap(if mac { 5.0 } else { 6.0 })
        .center_y()
        .radius(t.btn_radius)
        .role("button")
        .label(format!("Model: {}", what.join(", ")))
        .help("Model, Effort and Fast Mode")
        .expanded(open)
        .focusable(ready)
        .disabled(!ready)
        .child(agent_mark(sess.agent, if mac { 13.0 } else { 14.0 }, ink))
        .child(text(clip(&chip_label(&name), 28)).font(TextStyle::new(if mac { 12.5 } else { 13.5 }, if mac { 400.0 } else { 500.0 })).color(ink));
    if fast_on {
        b = b.child(icon(&ic::BOLT, if mac { 11.0 } else { 12.0 }).color(ink));
    }
    if open {
        b = b.fill(Color::WHITE.alpha(0.10));
    }
    if !ready {
        return Some(b);
    }
    Some(b.hover(Color::WHITE.alpha(0.07)).press(Color::WHITE.alpha(0.12)).on_press(|s: &mut App| {
        s.toggle_model_menu();
    }))
}

/// The model popover's search field: typing narrows the list, the arrows pick, Return sets.
fn model_search_field(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let input = rune::text_input(&s.model_search, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("model-search-field")
        .label("Search models")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Search models", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.model_search)
        .on_input_key(|s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| s.model_search_key(ev, tx));
    let mut field = row()
        .key("model-search")
        .w_full()
        .h(if mac { 26.0 } else { 34.0 })
        .px(if mac { 8.0 } else { 10.0 })
        .gap(if mac { 6.0 } else { 8.0 })
        .center_y()
        .radius(t.btn_radius)
        .fill(t.field)
        .child(icon(&ic::SEARCH, if mac { 12.0 } else { 14.0 }).color(t.text2))
        .child(input);
    if mac {
        field = field.border(0.5, t.field_border);
    }
    if !s.model_search.text.is_empty() {
        field = field.child(row().role("button").label("Clear search").help("Clear search").on_press(|s: &mut App| {
            s.model_search.replace_text("");
            s.model_search.focused = true;
        }).child(icon(&ic::XMARK_CIRCLE, 13.0).color(t.text3)));
    }
    field
}

/// The popover's width.
fn popover_w(t: &Theme) -> f32 {
    if t.mac() { 300.0 } else { 320.0 }
}

/// The model popover over its chip (NSPopover on macOS, GtkPopover on GNOME, each with its
/// arrow): the models, an effort slider and the fast-mode switch, each only when the session
/// has it. Escape or a click outside closes it (the menu layer).
pub fn model_popover(s: &App, sess: &Session, t: &Theme) -> Vec<El> {
    let mac = t.mac();
    let sid = sess.session_id.clone();
    // The panel's inset, and each section's inside it.
    let (pad, inset) = (6.0, if mac { 8.0 } else { 10.0 });
    let w = popover_w(t);
    let mut sections: Vec<El> = vec![];
    let title = |l: &str| text(l.to_string()).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, MEDIUM)).color(if mac { t.text3 } else { t.text2 });
    if let Some(o) = App::config_option(sess, "model") {
        let found = s.model_matches();
        let searching = o.options.len() > crate::model::MODEL_SEARCH_FROM;
        let picked = if searching { Some(s.model_picked(&found)) } else { None };
        let row_h = if mac { 30.0 } else { 40.0 };
        // No taller than the slash menu: a longer list scrolls.
        let mut list = col()
            .key("model-list")
            .w_full()
            .max_h(row_h * crate::model::MODEL_ROWS as f32)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .gap(0.0)
            .role("listbox")
            .label(o.name.clone())
            .focus_group();
        for (i, v) in found.iter().enumerate() {
            let on = v.value == o.current_value;
            let (sid, id, val) = (sid.clone(), o.id.clone(), v.value.clone());
            let mut names = col().grow(1.0).min_w(0.0).gap(1.0).child(text(v.name.clone()).font(TextStyle::new(if mac { 13.0 } else { 14.5 }, 400.0)).color(t.text).truncate());
            if let Some(d) = &v.description {
                names = names.child(text(clip(d, 48)).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2).truncate());
            }
            let mut r = row()
                .key(format!("model-{}", v.value))
                .w_full()
                .min_h(row_h)
                .px(if mac { 8.0 } else { 10.0 })
                .py(if mac { 4.0 } else { 5.0 })
                .gap(10.0)
                .center_y()
                .radius(t.row_radius)
                .role("option")
                .checked(on)
                .label(v.name.clone())
                .focusable(true)
                .hover(Color::WHITE.alpha(if mac { 0.07 } else { 0.08 }))
                .press(Color::WHITE.alpha(0.12))
                .on_press(move |s: &mut App| {
                    s.set_config(&sid, &id, &val);
                })
                .child(names);
            if picked == Some(i) {
                r = r.fill(Color::WHITE.alpha(0.10));
            }
            r = r.child(if on { icon(&ic::CHECK, 14.0).color(t.accent) } else { el().size(14.0, 14.0) });
            list = list.child(r);
        }
        if found.is_empty() {
            list = list.child(row().key("model-none").w_full().h(row_h * 1.5).center().child(t.small(format!("No model matches “{}”", s.model_search.text.trim()))));
        }
        let mut sec = col().w_full().gap(if mac { 4.0 } else { 6.0 }).child(title(&o.name).px(if mac { 8.0 } else { 10.0 }));
        if searching {
            sec = sec.child(model_search_field(s, t));
        }
        sections.push(sec.child(list));
    }
    if let Some(o) = App::config_option(sess, "thought_level") {
        sections.push(effort_section(s, &sid, o, w - 2.0 * (pad + inset), t).px(inset));
    }
    if let Some(o) = App::fast_option(sess) {
        if let Some(on_val) = App::fast_toggle_value(o) {
            let on = App::is_fast_on(o);
            let (sid, id, on_val) = (sid.clone(), o.id.clone(), on_val.to_string());
            let heading = if o.name.eq_ignore_ascii_case("speed") { "Fast mode" } else { o.name.as_str() };
            let desc = o
                .options
                .iter()
                .find(|v| v.value == on_val)
                .and_then(|v| v.description.as_deref())
                .or(o.description.as_deref());
            let mut label = col().grow(1.0).min_w(0.0).gap(1.0).child(text(heading.to_string()).font(TextStyle::new(if mac { 13.0 } else { 14.5 }, 400.0)).color(t.text));
            if let Some(d) = desc {
                label = label.child(text(clip(d, 48)).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2).truncate());
            }
            sections.push(
                row()
                    .key("fast-mode")
                    .w_full()
                    .px(if mac { 8.0 } else { 10.0 })
                    .py(if mac { 2.0 } else { 4.0 })
                    .gap(10.0)
                    .center_y()
                    .child(label)
                    .child(t.switch(on, heading, move |s: &mut App| s.set_config(&sid, &id, if on { "off" } else { &on_val })).key("fast-switch")),
            );
        } else {
            let mut pills = row().w_full().gap(4.0).padding(2.0).radius(t.btn_radius).fill(Color::WHITE.alpha(0.06)).role("radiogroup").label(o.name.clone());
            for v in &o.options {
                let on = v.value == o.current_value;
                let (sid, id, val) = (sid.clone(), o.id.clone(), v.value.clone());
                let mut b = row()
                    .key(format!("speed-{}", v.value))
                    .grow(1.0)
                    .min_w(0.0)
                    .h(if mac { 24.0 } else { 28.0 })
                    .px(6.0)
                    .center()
                    .radius((t.btn_radius - 2.0).max(2.0))
                    .role("radio")
                    .checked(on)
                    .label(v.name.clone())
                    .focusable(true)
                    .hover(Color::WHITE.alpha(0.07))
                    .press(Color::WHITE.alpha(0.12))
                    .on_press(move |s: &mut App| s.set_config(&sid, &id, &val))
                    .child(text(v.name.clone()).font(TextStyle::new(if mac { 12.0 } else { 13.0 }, if on { MEDIUM } else { 400.0 })).color(if on { t.text } else { t.text2 }).truncate());
                if on {
                    b = b.fill(Color::WHITE.alpha(0.14));
                }
                pills = pills.child(b);
            }
            let current_desc = o
                .options
                .iter()
                .find(|v| v.value == o.current_value)
                .and_then(|v| v.description.as_deref())
                .or(o.description.as_deref());
            let mut sec = col()
                .key("fast-mode")
                .w_full()
                .px(if mac { 8.0 } else { 10.0 })
                .gap(if mac { 6.0 } else { 8.0 })
                .child(title(&o.name))
                .child(pills);
            if let Some(d) = current_desc {
                sec = sec.child(text(clip(d, 48)).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2).truncate());
            }
            sections.push(sec);
        }
    }
    for o in App::toggle_options(sess) {
        let on = o.current_value == "on";
        let (sid, id) = (sid.clone(), o.id.clone());
        let mut label = col().grow(1.0).min_w(0.0).gap(1.0).child(text(o.name.clone()).font(TextStyle::new(if mac { 13.0 } else { 14.5 }, 400.0)).color(t.text));
        if let Some(d) = &o.description {
            label = label.child(text(clip(d, 48)).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2).truncate());
        }
        sections.push(
            row()
                .key(format!("toggle-{}", o.id))
                .w_full()
                .px(if mac { 8.0 } else { 10.0 })
                .py(if mac { 2.0 } else { 4.0 })
                .gap(10.0)
                .center_y()
                .child(label)
                .child(t.switch(on, &o.name, move |s: &mut App| s.set_config(&sid, &id, if on { "off" } else { "on" })).key(format!("toggle-switch-{}", o.id))),
        );
    }
    let n = sections.len();
    let mut panel = col()
        .key("model-popover")
        .w(w)
        .padding(pad)
        .radius(t.box_radius)
        .fill(t.float_fill)
        .backdrop_blur(24.0)
        .border(if mac { 0.5 } else { 1.0 }, Color::WHITE.alpha(if mac { 0.13 } else { 0.12 }))
        .shadow(2.0, 6.0, Color::BLACK.alpha(0.35)).shadow(12.0, 32.0, Color::BLACK.alpha(0.45)).box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .role("dialog")
        .label("Model")
        .focus_return("model-chip");
    for (i, sec) in sections.into_iter().enumerate() {
        panel = panel.child(sec.py(if mac { 6.0 } else { 8.0 }));
        if i + 1 < n {
            let line = el().h(if mac { 0.5 } else { 1.0 }).grow(1.0).fill(Color::WHITE.alpha(if mac { 0.10 } else { 0.08 }));
            panel = panel.child(row().w_full().my(4.0).px(if mac { inset } else { 0.0 }).child(line));
        }
    }
    let arrow_h = if mac { 10.0 } else { 8.0 };
    let gap = 2.0;
    let panel = panel.anchored("model-chip", rune::Side::Top, rune::Align::End, gap + arrow_h - 0.6);
    let arrow = if mac { icon(&ic::POPOVER_ARROW_MAC, 20.0) } else { icon(&ic::POPOVER_ARROW_GNOME, 16.0) };
    let arrow = arrow.key("model-popover-arrow").a11y_hidden().anchored("model-chip", rune::Side::Top, rune::Align::Center, gap);
    vec![panel, arrow]
}

/// "Effort  High" over a stepped slider: one stop per level, tick dots, a neutral track.
/// Dragging moves the knob and sets the level on release; arrow keys step it.
fn effort_section(s: &App, sid: &str, o: &SessionConfigOption, width: f32, t: &Theme) -> El {
    let mac = t.mac();
    let n = o.options.len();
    let at = s.effort_drag.filter(|&i| i < n).unwrap_or_else(|| crate::model::stop_of(o));
    let level = o.options.get(at).map(|v| v.name.clone()).unwrap_or_default();
    let knob = if mac { 18.0 } else { 20.0 };
    let track_h = if mac { 4.0 } else { 6.0 };
    let span = (width - knob).max(1.0);
    let x_of = |i: usize| if n < 2 { 0.0 } else { span * i as f32 / (n - 1) as f32 };
    let top = (knob - track_h) / 2.0;
    let mut slider = col()
        .key("effort-slider")
        .w(width)
        .h(knob)
        .role("slider")
        .label(o.name.clone())
        .a11y_value(level.clone())
        .range_value(at as f64, 0.0, n.saturating_sub(1) as f64)
        .range_step(1.0)
        .focus_ring(2.0, 1.0, t.focus)
        .child(el().pin(Some(knob / 2.0), Some(top), None, None).w(span).h(track_h).radius(track_h / 2.0).fill(Color::WHITE.alpha(if mac { 0.12 } else { 0.15 })))
        .child(el().pin(Some(knob / 2.0 - track_h / 2.0), Some(top), None, None).w(x_of(at) + track_h).h(track_h).radius(track_h / 2.0).fill(Color::WHITE.alpha(if mac { 0.55 } else { 0.6 })));
    let dot = 4.0;
    for i in 0..n {
        let filled = i <= at;
        slider = slider.child(el().pin(Some(knob / 2.0 + x_of(i) - dot / 2.0), Some((knob - dot) / 2.0), None, None).size(dot, dot).radius(dot / 2.0).fill(if filled { Color::BLACK.alpha(0.28) } else { Color::WHITE.alpha(0.3) }));
    }
    slider = slider.child(el().key("effort-knob").pin(Some(x_of(at)), Some(0.0), None, None).size(knob, knob).radius(knob / 2.0).fill(rune::color::hex("#ececec").unwrap_or(Color::WHITE)).shadow(1.0, 3.0, Color::BLACK.alpha(0.35)));
    let values: Vec<String> = o.options.iter().map(|v| v.value.clone()).collect();
    let current = crate::model::stop_of(o);
    let (sid1, id1, v1) = (sid.to_string(), o.id.clone(), values.clone());
    let (sid2, id2, v2) = (sid.to_string(), o.id.clone(), values.clone());
    let (sid3, id3, v3) = (sid.to_string(), o.id.clone(), values);
    let slider = slider
        .on_drag(move |s: &mut App, d: &mut rune::Drag, _: &mut Tx| {
            let i = crate::model::stop_at(v1.len(), d.x - knob / 2.0, span);
            match d.phase {
                rune::Phase::Down | rune::Phase::Move => s.effort_drag = Some(i),
                rune::Phase::Up => {
                    s.effort_drag = None;
                    if !d.cancelled() && i != current {
                        s.set_config(&sid1, &id1, &v1[i]);
                    }
                }
            }
        })
        .on_step(move |s: &mut App, delta: i32, _: &mut Tx| {
            let i = crate::model::step_stop(v2.len(), current, delta);
            if i != current {
                s.set_config(&sid2, &id2, &v2[i]);
            }
        })
        .on_step_limit(move |s: &mut App, max: bool, _: &mut Tx| {
            let i = if max { v3.len().saturating_sub(1) } else { 0 };
            if i != current {
                s.set_config(&sid3, &id3, &v3[i]);
            }
        });
    col()
        .key("effort")
        .w_full()
        .gap(if mac { 8.0 } else { 10.0 })
        .child(
            row()
                .w_full()
                .center_y()
                .child(text(o.name.clone()).font(TextStyle::new(if mac { 13.0 } else { 14.5 }, 400.0)).color(t.text))
                .child(el().grow(1.0))
                .child(text(level).font(TextStyle::new(if mac { 13.0 } else { 14.5 }, 400.0)).color(t.text2)),
        )
        .child(slider)
}

/// Attach and microphone buttons, or the recording strip while recording.
fn media_controls(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    match &s.mic {
        Mic::Recording(r) => {
            let secs = r.seconds();
            let level = (s.mic_level * 4.0).clamp(0.05, 1.0);
            row()
                .key("recording")
                .gap(8.0)
                .center_y()
                .child(t.icon_button(&ic::STOP, 14.0, &format!("{} ({})", if s.live.is_some() { "Stop Dictating" } else { "Stop and Transcribe" }, keys(s.look, Cmd::Dictate)), |s, _| s.mic_press()))
                .child(t.dot(t.danger, 8.0))
                .child(text(format!("{}:{:02}", secs / 60, secs % 60)).font(TextStyle::new(t.fs, MEDIUM)).color(t.text))
                .child(row().w(60.0).h(4.0).radius(2.0).fill(Color::WHITE.alpha(0.12)).child(el().w(60.0 * level).h(4.0).radius(2.0).fill(t.text)))
                .child(t.icon_act(&ic::TRASH, "Discard the dictation", |s| s.mic_cancel()))
        }
        Mic::Transcribing => row().key("transcribing").gap(8.0).px(6.0).center_y().child(t.small(if s.live.is_some() { "Finishing…" } else { "Transcribing…" })),
        Mic::Idle => {
            let mic_help = match &s.voice {
                Some(v) if v.ready && v.streaming => format!("Dictate ({}): talk, then press {} to send", keys(s.look, Cmd::Dictate), if mac { "Return" } else { "Enter" }),
                Some(v) if v.ready => format!("Dictate ({}): click, talk, click again", keys(s.look, Cmd::Dictate)),
                Some(v) if v.progress.is_some() => "Dictate: the speech model is downloading".to_string(),
                _ => format!("Dictate ({}; downloads a speech model once)", keys(s.look, Cmd::Dictate)),
            };
            row()
                .key("media")
                .gap(if mac { 2.0 } else { 4.0 })
                .center_y()
                // macOS composers attach with a plus (Messages); GNOME's with a paperclip.
                .child(t.icon_button(if mac { &ic::PLUS } else { &ic::CLIP }, if mac { 14.0 } else { 16.0 }, &format!("Attach Files ({})", keys(s.look, Cmd::Attach)), |s, tx| run(s, Cmd::Attach, tx)).key("attach"))
                .child(t.icon_button(&ic::MIC, if mac { 15.0 } else { 16.0 }, &mic_help, |s, _| s.mic_press()).key("mic"))
        }
    }
}

/// The one-time question before the speech model downloads, then its progress.
pub(crate) fn voice_offer(s: &App, t: &Theme) -> Option<El> {
    let v = s.voice.as_ref()?;
    if let Some(p) = &v.progress {
        let pct = p.received * 100 / p.total.max(1);
        return Some(t.small(format!("Downloading the speech model for voice input… {pct}% of {} MB", p.total / 1_000_000)).key("voice-progress"));
    }
    if !s.ask_voice_download {
        return None;
    }
    Some(
        col()
            .key("voice-offer")
            .w_full()
            .gap(8.0)
            .padding(14.0)
            .radius(t.card_radius)
            .fill(t.card)
            .border(0.5, t.card_border)
            .child(t.strong("Download the speech model?"))
            .child(
                t.small(format!(
                    "Voice input turns speech into text on this computer with {} ({} MB, downloaded once). Your recordings never leave your machines. Phones paired with this host use it too.",
                    v.model,
                    v.download_bytes / 1_000_000
                ))
                .wrap_anywhere(),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(el().grow(1.0))
                    .child(t.button("Not Now", Btn::Default, None, |s| s.ask_voice_download = false))
                    .child(t.button("Download", Btn::Primary, None, |s| s.download_voice()).default_button()),
            ),
    )
}

/// The widest an attached image's picture gets in its chip (a wide screenshot), in points.
const PREVIEW_MAX_W: f32 = 56.0;

/// Files waiting to go with the next message.
fn file_chips(s: &App, id: &str, t: &Theme) -> Option<El> {
    let files = s.files.get(id).filter(|f| !f.is_empty())?;
    let mut r = row().key("files").w_full().gap(6.0).px(10.0).pt(10.0).flex_wrap();
    for f in files {
        let lid = f.local_id;
        let (note, color) = match &f.state {
            FileState::Uploading => ("uploading…".to_string(), t.text3),
            FileState::Ready(a) => (human_size(a.size), t.text3),
            FileState::Failed(e) => (format!("failed: {e}"), t.danger),
        };
        // An image shows a small picture of itself (once decoded), so pasted images can be
        // told apart; other files, and images still decoding, show the file mark.
        let pic = f.preview.as_ref().and_then(|img| Some((img, img.size()?)));
        let mut chip = row()
            .key(format!("file-{lid}"))
            .h(if pic.is_some() { 44.0 } else { 30.0 })
            .gap(7.0)
            .center_y()
            .pl(if pic.is_some() { 6.0 } else { 8.0 })
            .pr(6.0)
            .radius(t.btn_radius)
            .fill(Color::WHITE.alpha(0.08));
        chip = match pic {
            Some((img, [w, h])) => {
                let (bw, bh) = (PREVIEW_MAX_W, crate::model::PREVIEW_PT);
                let scale = (bw / w.max(1) as f32).min(bh / h.max(1) as f32).min(1.0);
                let (w, h) = ((w as f32 * scale).round().max(12.0), (h as f32 * scale).round().max(12.0));
                chip.child(
                    row().w(bw.min(w.max(bh))).h(bh).center().child(
                        el().key(format!("file-preview-{lid}"))
                            .size(w, h)
                            .radius(4.0)
                            .clip_rounded(4.0)
                            .border(0.5, Color::WHITE.alpha(0.12))
                            .pixels_fit(img.pixels(), rune::SurfaceFit::Fill),
                    ),
                )
            }
            None => chip.child(icon(&ic::FILE_SM, 13.0).color(t.text2)),
        };
        r = r.child(
            chip
                .child(text(clip(&f.name, 40)).font(TextStyle::new(12.0, 400.0)).color(t.text))
                .child(text(note).font(TextStyle::new(12.0, 400.0)).color(color))
                .child(
                    row()
                        .role("button")
                        .label(format!("Remove {}", f.name)).help("Remove this file")
                        .on_press(move |s: &mut App| s.remove_file(lid))
                        .child(icon(&ic::XMARK_CIRCLE, 14.0).color(Color::WHITE.alpha(0.18))),
                ),
        );
    }
    Some(r)
}

/// The Reply button over the transcript's selected text, once the press making it is released,
/// while the session can take a message: above the selection's first line in view, else
/// under its last. A press on it leaves the selection be, so it can read it.
pub fn reply_button(s: &App, t: &Theme, cx: &mut rune::Cx<App>) -> Option<El> {
    s.chat_selection.as_ref()?;
    if !s.can_prompt() || s.menu.is_some() {
        return None;
    }
    let vp = cx.layout_with("transcript", |r| r)?;
    let (top, bottom) = (vp[1], vp[1] + vp[3]);
    let rects: Vec<[f32; 4]> = cx.selection_rects().into_iter().filter(|r| r[1] + r[3] > top && r[1] < bottom).collect();
    let (first, last) = (rects.first()?, rects.last()?);
    let h = if t.mac() { 28.0 } else { 32.0 };
    let w = h;
    let above = first[1] - h - 6.0;
    let y = if above >= top { above } else { (last[1] + last[3] + 6.0).min(bottom - h) };
    let x = first[0].min(vp[0] + vp[2] - w - 8.0).max(vp[0] + 8.0);
    Some(
        t.floating(row(), 2)
            .key("reply-selection")
            .size(w, h)
            .center()
            .radius(h / 2.0)
            .role("button")
            .label("Reply to the selected text")
            .help("Reply: quote this in your message")
            .hover(Color::WHITE.alpha(0.08))
            .press(Color::WHITE.alpha(0.14))
            .press_scale(crate::look::PRESS_SCALE)
            .keeps_text_selection()
            .on_press(|s: &mut App, tx: &mut Tx| s.reply_to_selection(tx))
            .child(icon(&ic::REPLY, 14.0).color(t.text))
            .pin(Some(x.round()), Some(y.round()), None, None),
    )
}

/// Over the top of a transcript scrolled more than a screen down: a pill that takes it back
/// to the first message (also ⌘↑ / Ctrl+Home).
/// The transcript's way to its ends and its middle: a few short lines at its leading edge,
/// in the margin so they cover nothing. The first goes to the first message and the last to
/// the latest; those between go to your messages a quarter, half and three quarters of the way
/// through (one in the middle for a short session, three for a long one). Each says where it
/// goes in its tooltip.
pub fn to_top_button(s: &App, t: &Theme, cx: &mut rune::Cx<App>) -> Option<El> {
    let crate::model::Screen::Session(id) = &s.screen else { return None };
    if s.menu.is_some() {
        return None;
    }
    let events: &[Event] = s.transcripts.get(id).map(|t| t.events.as_slice()).unwrap_or(&[]);
    let prompts: Vec<&Event> = events.iter().filter(|e| e.kind == EventType::Prompt).collect();
    let pins = s.active_session_message_pins(id);
    // Worth having once there is somewhere to go (or pins exist).
    if prompts.len() < NAV_FROM && pins.is_empty() {
        return None;
    }
    let vp = cx.layout_with("transcript", |r| r)?;
    let between = if prompts.len() >= NAV_LONG { 3 } else if prompts.len() >= NAV_FROM { 1 } else { 0 };
    // Everything in whole device pixels: on a display scaled by a fraction (1.2×, 1.5×) a
    // 2 pt line would otherwise come out a pixel thicker in some rows than in others.
    let scale = cx.env().scale.max(0.5);
    let px = |pt: f32| (pt * scale).round().max(1.0) / scale;
    let (row_h, line_h) = (px(12.0), px(2.0));
    let line_top = px((12.0 - 2.0) / 2.0);
    let said = |e: &Event| clip(&one_line(e.payload["text"].as_str().unwrap_or("")), 60);
    let line = |key: String, tip: String, keys: String, accent: bool, f: Box<dyn Fn(&mut App, &mut Tx)>| {
        let base_fill = if accent { t.accent_text } else { Color::WHITE.alpha(0.28) };
        let hover_fill = if accent { t.accent_text } else { Color::WHITE };
        let hit = row()
            .key(key)
            .size(NAV_W, row_h)
            .items_start()
            .role("button")
            .label(tip.clone())
            .help(tip)
            .help_side(rune::Side::Right)
            .hover_group()
            .on_press(move |s: &mut App, tx: &mut Tx| f(s, tx))
            .child(el().w(px(if accent { 14.0 } else { 12.0 })).h(line_h).mt(line_top).radius(line_h / 2.0).fill(base_fill).group_color(hover_fill).group_opacity(if accent { 0.85 } else { 0.55 }, 1.0));
        t.help_keys(hit, &keys)
    };
    let mut c = col().key("transcript-nav").gap(0.0).role("navigation").label("Places in this conversation");
    let mut count = 0usize;
    if prompts.len() >= NAV_FROM {
        c = c.child(line("to-top".into(), "First message".into(), crate::commands::label(s.look, crate::commands::Cmd::ScrollTop), false, Box::new(|s, tx| s.scroll_transcript(true, tx))));
        count += 1;
        for i in 1..=between {
            let p = prompts[(prompts.len() - 1) * i / (between + 1)];
            let key = format!("row-ev-{}", p.seq);
            c = c.child(line(format!("nav-{i}"), said(p), String::new(), false, Box::new(move |_, tx| tx.scroll_into_view(key.clone()))));
            count += 1;
        }
    }
    for pin in pins.iter().take(5) {
        let sid_owned = id.to_string();
        let seq = pin.event_seq;
        let tip = format!("Pinned: {}", clip(&pin.title, 56));
        c = c.child(line(
            format!("nav-pin-{}", pin.pin_id),
            tip,
            String::new(),
            true,
            Box::new(move |s, tx| s.jump_to_message(&sid_owned, seq, tx)),
        ));
        count += 1;
    }
    if prompts.len() >= NAV_FROM {
        c = c.child(line("to-bottom".into(), "Latest message".into(), crate::commands::label(s.look, crate::commands::Cmd::ScrollBottom), false, Box::new(|s, tx| s.scroll_transcript(false, tx))));
        count += 1;
    }
    let h = row_h * count as f32;
    Some(c.pin(Some(px(vp[0] + NAV_LEFT)), Some(px(vp[1] + (vp[3] - h) / 2.0)), None, None))
}

/// A session has the lines once you have sent this many messages, and five of them from
/// [`NAV_LONG`].
const NAV_FROM: usize = 3;
const NAV_LONG: usize = 12;
/// The width of a line's place to press: the margin beside the messages.
const NAV_W: f32 = 14.0;
/// How far the lines stand from the transcript's leading edge (the sidebar's, when it shows).
const NAV_LEFT: f32 = 12.0;

// ---------------------------------------------------------------------------
// Transcript rows
// ---------------------------------------------------------------------------

pub(crate) fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The message box's text styled as the Markdown it is (see [`crate::mdlive`]): bold and
/// italic as such, code monospaced on a faint ground, quotes and Markdown's own marks dimmed,
/// a link's words in the accent colour. Struck-through text is dimmed: a field can't strike.
pub(crate) fn live_spans(src: &str, t: &Theme) -> Vec<rune::Span> {
    use crate::mdlive::Style;
    crate::mdlive::runs(src)
        .into_iter()
        .map(|(r, st)| {
            let mut sp = rune::Span::new(r.start, r.end);
            if st.has(Style::BOLD) {
                sp = sp.weight(650.0);
            }
            if st.has(Style::ITALIC) {
                sp = sp.italic();
            }
            if st.has(Style::CODE) || st.has(Style::BLOCK) {
                sp = sp.mono();
            }
            if st.has(Style::CODE) && !st.has(Style::MARK) {
                sp = sp.bg(Color::WHITE.alpha(if t.mac() { 0.08 } else { 0.10 }), 1.0);
            }
            if st.has(Style::MARK) {
                sp = sp.color(t.text3);
            } else if st.has(Style::LINK) {
                sp = sp.color(t.accent_text);
            } else if st.has(Style::QUOTE) || st.has(Style::STRIKE) {
                sp = sp.color(t.text2);
            }
            sp
        })
        .collect()
}

/// A message of yours as Markdown, the way a reply draws it: lists, `code`, fenced blocks,
/// emphasis, links, quotes (what Reply puts in front of a passage). A line break you typed
/// stays a line break, and a wide table or a long line of code wraps inside the bubble.
pub(crate) fn prompt_text(src: &str, t: &Theme, k: &Kit) -> El {
    let st = MarkdownStyle::from_kit(k)
        .text(t.text)
        .body_font(TextStyle::new(t.fs, 400.0).lh((t.fs * 1.45).round()))
        .inline_code_bg(Color::WHITE.alpha(if t.mac() { 0.10 } else { 0.12 }))
        .code_block(Color::BLACK.alpha(0.22), t.card_border)
        .code_block_font(TextStyle::new(t.fs_mono, 400.0).mono().lh((t.fs_mono * 1.5).round()));
    Markdown::new(crate::mdcopy::keep_tags(src))
        .style(st)
        .selectable(true)
        .hard_breaks(true)
        .wrap_anywhere(true)
        .on_link(|s: &mut App, url: &str| {
            if is_web_link(url) {
                s.open_queue.push(url.to_string());
            }
        })
        .build(k)
}

/// A prompt bubble's text and attached file names (images too, unless they show as pictures).
fn prompt_body(p: &Value, with_images: bool, t: &Theme, k: &Kit) -> Vec<El> {
    let mut v = vec![];
    let tx = p["text"].as_str().unwrap_or("");
    if !tx.is_empty() {
        v.push(prompt_text(tx, t, k).key("words"));
    }
    let is_image = |a: &Value| a["mime"].as_str().is_some_and(|m| m.starts_with("image/"));
    for a in p["attachments"].as_array().into_iter().flatten().filter(|a| with_images || !is_image(a)) {
        let name = a["name"].as_str().unwrap_or("file");
        let size = a["size"].as_u64().map(human_size).unwrap_or_default();
        v.push(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&ic::FILE_SM, 13.0).color(t.text2))
                .child(text(format!("{name} · {size}")).font(TextStyle::new(12.0, 400.0)).color(t.text2).wrap_anywhere()),
        );
    }
    v
}

/// The user's message: its pictures, then the bubble with its words and other files
/// (no bubble for pictures alone), right-aligned.
fn prompt_column(s: &App, p: &Value, t: &Theme, k: &Kit) -> El {
    let pictures = s.host_keeps_images().then(|| image_strip(s, p, t)).flatten();
    let body = prompt_body(p, pictures.is_none(), t, k);
    let mut c = col().items_end().gap(6.0).max_w(520.0);
    if let Some(strip) = pictures {
        c = c.child(strip);
    }
    if !body.is_empty() {
        c = c.child(col().px(13.0).py(9.0).radius(16.0).fill(t.bubble).gradient(rune::color::hex("#30446a").unwrap_or(t.bubble), t.bubble).box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() }).gap(6.0).children(body));
    }
    c
}

/// Largest thumbnail of a sent image, in points.
const THUMB_W: f32 = 240.0;
const THUMB_H: f32 = 180.0;

/// A message's images as thumbnails; clicking one opens it in the viewer.
fn image_strip(s: &App, p: &Value, t: &Theme) -> Option<El> {
    let images = crate::model::sent_images(p);
    if images.is_empty() {
        return None;
    }
    let mut r = row().gap(6.0).flex_wrap().justify_end();
    for (id, name) in images {
        r = r.child(thumbnail(s, &id, &name, t));
    }
    Some(r)
}

fn thumbnail(s: &App, id: &str, name: &str, t: &Theme) -> El {
    let shown = match s.images.get(id) {
        Some(SentImage::Ready(img)) => img.size().map(|sz| (img, sz)),
        _ => None,
    };
    let base = el().key(format!("img-{id}")).radius(12.0).clip_rounded(12.0).border(0.5, Color::WHITE.alpha(0.12));
    if let Some((img, [w, h])) = shown {
        // Fit the box, never larger than the picture itself.
        let scale = (THUMB_W / w as f32).min(THUMB_H / h as f32).min(1.0);
        let (w, h) = ((w as f32 * scale).round().max(24.0), (h as f32 * scale).round().max(24.0));
        let open = id.to_string();
        return base
            .size(w, h)
            .pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
            .role("button")
            .label(format!("Show {name}"))
            .help(name.to_string())
            .focusable(true)
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut App| s.view_image(Some(open.clone())));
    }
    let why = match s.images.get(id) {
        Some(SentImage::Failed(e)) => Some(e.clone()),
        Some(SentImage::Ready(img)) => img.error().map(|e| e.to_string()),
        _ => None,
    };
    let note = if why.is_some() { "Can't show this image" } else { "Loading…" };
    let mut b = base.size(160.0, 110.0).fill(Color::WHITE.alpha(0.05)).padding(10.0).center();
    if let Some(why) = why {
        b = b.help(why);
    }
    b = b.child(
        col()
            .items_center()
            .gap(4.0)
            .child(icon(&ic::FILE_SM, 16.0).color(t.text2))
            .child(text(clip(name, 40)).font(TextStyle::new(12.0, 400.0)).color(t.text2).wrap_anywhere().align(rune::Align::Center))
            .child(text(note).font(TextStyle::new(11.0, 400.0)).color(t.text3)),
    );
    b.label(format!("{name}, {note}"))
}

/// The image being viewed, as large as the window allows, over everything. Esc, the close
/// button or a click beside it closes it.
pub fn image_viewer(s: &App, t: &Theme) -> Option<El> {
    let id = s.viewing.as_ref()?;
    let Screen::Session(sid) = &s.screen else { return None };
    let SentImage::Ready(img) = s.images.get(id)? else { return None };
    let [w, h] = img.size()?;
    let name = s
        .transcripts
        .get(sid)
        .and_then(|tr| tr.events.iter().filter(|e| e.kind == EventType::Prompt).flat_map(|e| crate::model::sent_images(&e.payload)).find(|(a, _)| a == id))
        .map(|(_, n)| n)
        .unwrap_or_else(|| "Image".into());
    let close = |s: &mut App| s.view_image(None);
    let bar = row()
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .child(text(format!("{name} · {w} × {h}")).font(TextStyle::new(13.0, MEDIUM)).color(Color::WHITE.alpha(0.9)).grow(1.0))
        .child(t.icon_button(&ic::CLOSE, 11.0, "Close (Esc)", move |s: &mut App, _: &mut Tx| close(s)).key("viewer-close"));
    let picture = el()
        .key("viewer-image")
        .aspect_fit(w as f32 / h as f32)
        .max_w(w as f32)
        .max_h(h as f32)
        .pixels_fit(img.pixels(), rune::SurfaceFit::Fit)
        .role("img")
        .label(name.clone());
    let stage = col().w_full().grow(1.0).min_h(0.0).px(24.0).pb(24.0).items_center().justify_center().child(picture);
    Some(
        crate::sheet::scrim("image-viewer", 0.88, close)
            .child(col().key("viewer").w_full().h_full().modal(true, close).child(bar).child(stage)),
    )
}

/// "Working…" with a spinner, while the agent is quiet.
fn working_row(label: &'static str, t: &Theme) -> El {
    row()
        .gap(if t.mac() { 6.0 } else { 8.0 })
        .center_y()
        .role("status")
        .label(label)
        .child(icon(&ic::SPINNER, 13.0).color(t.text2).looping(rune::LoopSpec::rotation(0.9)))
        .child(text(label).font(TextStyle::new(if t.mac() { 12.0 } else { 13.5 }, 400.0)).color(t.text2))
}

/// Seconds between two event times, "8.4 s" style.
pub(crate) fn secs(from: i64, to: i64) -> Option<String> {
    let ms = to - from;
    (ms > 0).then(|| if ms < 10_000 { format!("{:.1} s", ms as f64 / 1000.0) } else { format!("{} s", ms / 1000) })
}

/// Arguments as aligned `key  value` lines, as the approval card shows them.
fn arg_lines(args: &Value) -> String {
    match args {
        Value::Object(o) if !o.is_empty() => {
            let w = o.keys().map(|k| k.chars().count()).max().unwrap_or(0);
            o.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::String(_) => clip(&v.to_string(), 300),
                        _ => clip(&serde_json::to_string(v).unwrap_or_default(), 300),
                    };
                    format!("{k:w$}  {v}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Value::Null => String::new(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

pub(crate) fn pre(t: &Theme, body: String) -> El {
    text(body).font(TextStyle::new(t.fs_mono_small, 400.0).mono().lh((t.fs_mono_small * 1.55).round())).color(t.text2).wrap_anywhere().selectable(true)
}

/// A message of yours, at the right. `under`: a line below it saying it is queued or was
/// not sent, with what can be done about that; the message is then dimmed, as not (yet)
/// with the agent. `editable`: show a subtle Edit button for an already-sent message.
fn prompt_row(s: &App, session: &str, e: &Event, under: Option<El>, editable: bool, t: &Theme, k: &Kit) -> El {
    let p = &e.payload;
    let device = agenthost_proto::device_display_name(&str_of(&p["device"])).to_string();
    let is_editing = s
        .editing_prompt
        .as_ref()
        .is_some_and(|ed| ed.session_id == session && ed.prompt_seq == e.seq);
    let mut bubble = prompt_column(s, p, t, k);
    if under.is_some() {
        bubble = bubble.opacity(0.55);
    }
    let mut c = col().items_end().gap(4.0).max_w(520.0).child(bubble);
    if !device.is_empty() && device != "local" {
        c = c.child(text(format!("From {device} · {}", crate::view::short_age(e.ts, s.look))).font(TextStyle::new(t.fs_small, 400.0)).color(t.text3));
    }
    if let Some(u) = under {
        c = c.child(u);
    } else {
        let chip = crate::memory::chip(s, e, t);
        let pinned = s.find_message_pin(session, e.seq, None).is_some();
        let mut meta = row().gap(8.0).center_y();
        if let Some(ch) = chip {
            meta = meta.child(ch);
        }
        if editable {
            if is_editing {
                meta = meta.child(text("Editing…").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.accent_text));
            } else {
                let sid = session.to_string();
                let seq = e.seq;
                meta = meta.child(
                    t.icon_act(&ic::PENCIL, "Edit and resend from here", move |s: &mut App| {
                        s.begin_edit_prompt(&sid, seq);
                    })
                    .key(format!("edit-sent-{seq}")),
                );
            }
        }
        let sid_pin = session.to_string();
        let seq_pin = e.seq;
        let prompt_txt = str_of(&p["text"]);
        let pin_btn = row()
            .key(format!("pin-prompt-{seq_pin}"))
            .size(22.0, 22.0)
            .center()
            .radius(t.btn_radius)
            .fill(if pinned { t.accent.alpha(0.16) } else { Color::TRANSPARENT })
            .role("button")
            .label(if pinned { "Unpin prompt" } else { "Pin prompt" })
            .help(if pinned { "Unpin prompt" } else { "Pin prompt to session" })
            .focusable(true)
            .hover(Color::WHITE.alpha(0.08))
            .press(Color::WHITE.alpha(0.14))
            .group_opacity(if pinned { 1.0 } else { 0.0 }, 1.0)
            .on_press(move |s: &mut App| {
                s.toggle_message_pin(
                    &sid_pin,
                    seq_pin,
                    None,
                    MessagePinKind::Prompt,
                    None,
                    Some(prompt_txt.clone()),
                );
            })
            .child(icon(&ic::PIN, 12.0).color(if pinned { t.accent_text } else { t.text3 }));
        meta = meta.child(pin_btn);
        c = c.child(meta);
    }
    row().w_full().hover_group().child(el().grow(1.0)).child(c)
}

fn fate_label(label: &str, t: &Theme) -> El {
    text(label.to_string()).font(TextStyle::new(t.fs_small, 400.0)).color(t.text3)
}

/// Under a message waiting for the agent: "Queued", and Edit and Remove while the session
/// takes messages.
fn queued_line(session: &str, seq: i64, can_change: bool, t: &Theme) -> El {
    let mut r = row().gap(8.0).center_y().child(fate_label("Queued", t));
    if can_change {
        let (a, b) = (session.to_string(), session.to_string());
        r = r
            .child(t.icon_act(&ic::PENCIL, "Edit this message", move |s: &mut App| s.remove_waiting(&a, seq, true)).key(format!("queued-edit-{seq}")))
            .child(t.icon_act(&ic::TRASH, "Remove this message", move |s: &mut App| s.remove_waiting(&b, seq, false)).key(format!("queued-remove-{seq}")));
    }
    r
}

/// Under a message that was dropped: "Not sent", and Send Again until the conversation
/// has moved on.
fn not_sent_line(session: &str, seq: i64, again: bool, t: &Theme) -> El {
    let mut r = row().gap(8.0).center_y().child(fate_label("Not sent", t));
    if again {
        let a = session.to_string();
        r = r.child(t.icon_act(&ic::REFRESH, "Send again", move |s: &mut App| s.send_again(&a, seq)).key(format!("send-again-{seq}")));
    }
    r
}

/// Over the messages held back after a turn that did not finish: why, and Send Now.
fn held_line(session: &str, n: usize, t: &Theme) -> El {
    let what = if n == 1 { "This message is waiting: the turn before it didn't finish.".to_string() } else { format!("These {n} messages are waiting: the turn before them didn't finish.") };
    let a = session.to_string();
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().grow(1.0))
        .child(fate_label(&what, t))
        .child(t.icon_act(&ic::SEND, "Send the waiting messages now", move |s: &mut App| s.act("Send the waiting messages", m::SESSION_QUEUE_RESUME, json!({"session_id": a}), Refresh::None)).key("queue-resume"))
}

fn event_row(s: &App, sess: &Session, e: &Event, next_ts: Option<i64>, results: &HashMap<&str, &Event>, editable: bool, t: &Theme, k: &Kit) -> Option<El> {
    let mac = t.mac();
    let p = &e.payload;
    Some(match e.kind {
        EventType::Prompt => prompt_row(s, &sess.session_id, e, None, editable, t, k),
        // (Its key is the row's: `screen` and `activity` give it the same one again.)
        EventType::AgentMessage => settled_reply(s, &sess.session_id, e, t, k),
        EventType::AgentThought => {
            let key = format!("th-{}", e.seq);
            let open = s.expanded.contains(&key);
            let label = match next_ts.and_then(|n| ((n - e.ts) / 1000 > 0).then_some((n - e.ts) / 1000)) {
                Some(n) => format!("Thought for {n} second{}", if n == 1 { "" } else { "s" }),
                None => "Thought".to_string(),
            };
            let k2 = key.clone();
            let mut c = col().w_full().gap(6.0).child(
                row()
                    .gap(if mac { 6.0 } else { 8.0 })
                    .center_y()
                    .role("button")
                    .label(label.clone())
                    .focusable(true)
                    .on_press(move |s: &mut App| {
                        if !s.expanded.remove(&k2) {
                            s.expanded.insert(k2.clone());
                        }
                    })
                    .child(icon(if open { &ic::CHEVRON_D } else { &ic::CHEVRON_R }, 10.0).color(t.text2))
                    .child(text(label).font(TextStyle::new(if mac { 12.0 } else { 13.5 }, 400.0)).color(t.text2)),
            );
            if open {
                c = c.child(text(clip(&str_of(&p["text"]), 4000)).font(t.font_small()).color(t.text2).wrap_anywhere().selectable(true).pl(16.0));
            }
            c
        }
        EventType::ToolCall => tool_call(s, e, results, t),
        EventType::ToolResult => return None, // shown with its call
        // Side questions live in their own pane.
        EventType::SideQuestion | EventType::SideMessage | EventType::SideEnd => return None,
        // A subagent's words are in its panel, never in the main reply.
        // Drawn by `screen`, with the message it is about.
        EventType::SubagentMessage | EventType::PromptDropped | EventType::SessionCursor | EventType::SessionRewound => return None,
        // The session went on with another agent here: a line across, as where a fork began.
        EventType::AgentChanged => {
            let to = p["to"]["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("another agent");
            let from = p["from"]["name"].as_str().filter(|n| !n.is_empty());
            let by = agenthost_proto::device_display_name(&str_of(&p["device"])).to_string();
            let line = el().grow(1.0).h(1.0).fill(t.sep);
            let mut badge = row()
                .key(format!("agent-changed-{}", e.seq))
                .gap(5.0)
                .px(10.0)
                .py(3.0)
                .center_y()
                .radius(10.0)
                .fill(Color::WHITE.alpha(0.05))
                .label(format!("Continued with {to}"))
                .child(icon(&ic::HANDOFF, 11.0).color(t.text2))
                .child(text(format!("Continued with {}", clip(to, 60))).font(TextStyle::new(t.fs_small, 400.0)).color(t.text2));
            let mut help = match from {
                Some(f) => format!("Handed over from {f}"),
                None => "Handed over from another agent".to_string(),
            };
            if !by.is_empty() && by != "local" {
                help.push_str(&format!(", from {by}"));
            }
            help.push_str(". It was told what came before, and has no memory of its own of it.");
            badge = badge.help(help);
            row().w_full().gap(10.0).center_y().py(4.0).child(line.clone()).child(badge).child(line)
        }
        // Its own item, wrapped so it keeps its key under the row's.
        EventType::AgentFile => col().w_full().child(crate::agentfile::item(s, &sess.session_id, &crate::agentfile::parse(e)?, t, k)),
        EventType::DecisionRequested => {
            if let Some(did) = p["decision_id"].as_str() {
                if let Some(pending) = s.decisions.iter().find(|d| d.decision_id == did) {
                    return Some(col().w_full().child(decision_card(s, pending, t)));
                }
                // Check if this decision has a matching `DecisionResolved` event in the transcript.
                if let Some(res_ev) = s.transcripts.get(&sess.session_id).and_then(|tr| {
                    active_events(&tr.events).into_iter().rev().find(|ev| {
                        ev.kind == EventType::DecisionResolved
                            && ev.payload["decision_id"].as_str() == Some(did)
                    })
                }) {
                    return Some(col().w_full().child(resolved_decision_card(s, &sess.session_id, e, res_ev, t)));
                }
            }
            let title = p["title"].as_str().unwrap_or("Agent asked for a choice");
            let badge = row()
                .key(format!("decision-req-{}", e.seq))
                .gap(6.0)
                .px(10.0)
                .py(4.0)
                .center_y()
                .radius(t.box_radius)
                .fill(t.accent.alpha(0.12))
                .child(text(format!("Choice requested: {}", clip(title, 80))).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.accent_text));
            row().w_full().py(2.0).child(badge)
        }
        EventType::DecisionResolved => {
            // If the matching `DecisionRequested` event is in the active transcript, it already
            // renders the unified resolved card, so avoid duplicating a second pill below it.
            if let Some(did) = p["decision_id"].as_str() {
                let has_req = s.transcripts.get(&sess.session_id).is_some_and(|tr| {
                    active_events(&tr.events).into_iter().any(|ev| {
                        ev.kind == EventType::DecisionRequested
                            && ev.payload["decision_id"].as_str() == Some(did)
                    })
                });
                if has_req {
                    return None;
                }
            }
            return Some(col().w_full().child(resolved_decision_card(s, &sess.session_id, e, e, t)));
        }
        EventType::PinBatchApplied => {
            let count = p["count"].as_u64().unwrap_or(0);
            let plural = if count == 1 { "" } else { "s" };
            let badge = row()
                .key(format!("pin-batch-{}", e.seq))
                .gap(6.0)
                .px(10.0)
                .py(4.0)
                .center_y()
                .radius(t.box_radius)
                .fill(t.ok.alpha(0.12))
                .child(text(format!("Sent {count} review comment{plural}")).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.ok));
            row().w_full().py(2.0).child(badge)
        }
        EventType::NetDenied => {
            let host = str_of(&p["host"]);
            let ws = sess.workspace_id.clone();
            let ws_name = s.workspace(&sess.workspace_id).map(|w| w.name.clone()).unwrap_or_else(|| "this workspace".into());
            // As the host's proxy would decide now: an extra host may be a wildcard (`*.example.com`).
            let port = p["port"].as_u64().and_then(|n| u16::try_from(n).ok()).unwrap_or(443);
            let allowed = s.workspace(&sess.workspace_id).is_some_and(|w| w.network.names(&host, port) || w.network.presets.contains(&NetworkPreset::Web))
                || sess.allowed_hosts.iter().any(|e| agenthost_proto::host_entry_matches(e, &host, port));
            let h2 = host.clone();
            let (h3, sid) = (host.clone(), sess.session_id.clone());
            // Why, when it is more than the list: you said no, or nobody answered.
            let reason = str_of(&p["reason"]);
            let why = match reason.as_str() {
                "" | "host is not on the allow list" => if mac { "This workspace's network rules don't include it.".to_string() } else { "Not in this workspace's network rules".to_string() },
                r => {
                    let mut cs = r.chars();
                    cs.next().map(|c| c.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
                }
            };
            let mut r = row()
                .w_full()
                .gap(if mac { 10.0 } else { 12.0 })
                .center_y()
                .radius(t.card_radius)
                .px(if mac { 12.0 } else { 14.0 })
                .py(if mac { 9.0 } else { 10.0 })
                .fill(t.warn_tint)
                .child(icon(&ic::WARN, 16.0).color(if mac { t.warn } else { rune::color::hex("#f8e45c").unwrap_or(t.warn) }))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(text(format!("Blocked {host}")).font(TextStyle::new(t.fs, if mac { 500.0 } else { 400.0 })).color(t.text).wrap_anywhere())
                        .child(t.small(why).wrap_anywhere()),
                );
            if mac {
                r = r.border(0.5, t.warn_border);
            }
            if allowed {
                r.child(t.small("Allowed"))
            } else {
                let this_session = t
                    .small_button("This Session", move |s: &mut App| {
                        s.act("Allow host", m::SESSION_ALLOW_HOST, json!({"session_id": sid, "host": h3, "port": port}), Refresh::None);
                        s.notice = Some(format!("This session can now reach {h3}."));
                    })
                    .key("allow-session")
                    .help("Let only this session reach it");
                r = r.child(this_session);
                if s.admin {
                    r = r.child(t.small_button(&format!("Allow for {}", clip(&ws_name, 24)), move |s: &mut App| {
                        s.act("Allow host", m::WORKSPACE_UPDATE, json!({"workspace_id": ws, "add_custom_host": h2}), Refresh::Workspaces);
                        s.notice = Some(format!("{h2} is now allowed in {ws_name}."));
                    }));
                }
                r
            }
        }
        EventType::ApprovalRequested => approval_card(s, sess, e, t)?,
        EventType::ApprovalResolved if p["withdrawn"] == true => t.faint("Request withdrawn by the agent".to_string()),
        EventType::ApprovalResolved => {
            let decision = str_of(&p["decision"]);
            let by = agenthost_proto::device_display_name(&str_of(&p["device"])).to_string();
            let word = match decision.as_str() {
                "approve" | "approved" => "Approved",
                "deny" | "denied" => "Denied",
                d => return Some(t.faint(format!("Request {d}"))),
            };
            let by = if p["timed_out"] == true { " (timed out)".to_string() } else if by.is_empty() || by == "local" { String::new() } else { format!(" from {by}") };
            t.faint(format!("{word}{by}"))
        }
        EventType::SessionState => {
            if let Some(origin) = p.get("forked_from") {
                let parent_id = origin["session_id"].as_str().unwrap_or_default().to_string();
                let parent_title = origin["title"]
                    .as_str()
                    .filter(|t| !t.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| s.session(&parent_id).and_then(|x| x.title.clone()))
                    .unwrap_or_else(|| "previous session".into());
                let label = format!("Forked from {}", clip(&parent_title, 60));
                let line = el().grow(1.0).h(1.0).fill(t.sep);
                let mut badge = row()
                    .key("forked-from-divider")
                    .gap(5.0)
                    .px(10.0)
                    .py(3.0)
                    .center_y()
                    .radius(10.0)
                    .fill(Color::WHITE.alpha(0.05))
                    .child(icon(&ic::BRANCH, 11.0).color(t.text2))
                    .child(text(label.clone()).font(TextStyle::new(t.fs_small, 400.0)).color(t.text2));
                if !parent_id.is_empty() && s.session(&parent_id).is_some() {
                    badge = badge
                        .role("button")
                        .label(label)
                        .help("Open the original session")
                        .focusable(true)
                        .hover(Color::WHITE.alpha(0.10))
                        .on_press(move |s: &mut App| s.open_session(&parent_id));
                }
                return Some(row().w_full().gap(10.0).center_y().py(4.0).child(line.clone()).child(badge).child(line));
            }
            let st = str_of(&p["state"]);
            // Only an end or a failure is news; the host starting or resuming the agent isn't.
            if st == "failed" {
                return Some(failed_event_row(s, sess, e, 1, t));
            }
            if st != "ended" {
                return None;
            }
            let line = format!("Session ended{}", p["reason"].as_str().map(|r| format!(": {r}")).unwrap_or_default());
            col().w_full().items_center().gap(4.0).child(t.faint(line))
        }
        EventType::TurnEnd => {
            let sr = str_of(&p["stop_reason"]);
            if sr == "end_turn" {
                return None;
            }
            let why = p["host_reason"].as_str().or(p["error"].as_str()).filter(|r| !r.is_empty());
            if sr != "error" {
                return Some(t.faint(format!("Turn {sr}{}", why.map(|r| format!(" — {r}")).unwrap_or_default())));
            }
            // A failed turn is a card, so a long reason reads at full width and isn't missed.
            let mac = t.mac();
            let mut words = col().grow(1.0).min_w(0.0).gap(1.0).child(t.strong("Turn failed"));
            if let Some(r) = why {
                words = words.child(text(clip(r, 2000)).font(t.font_small()).color(t.text2).selectable(true).wrap_anywhere());
            }
            let mut card = row()
                .key("turn-failed")
                .w_full()
                .gap(if mac { 10.0 } else { 12.0 })
                .center_y()
                .radius(t.card_radius)
                .px(if mac { 12.0 } else { 14.0 })
                .py(if mac { 9.0 } else { 10.0 })
                .fill(t.danger.alpha(0.10))
                .border(if mac { 0.5 } else { 1.0 }, t.danger.alpha(0.35))
                .child(icon(&ic::WARN, 16.0).color(t.danger))
                .child(words);
            // Its login ran out: sign in again from here (protocol 25).
            if p["sign_in"] == true {
                let (agent, profile) = (sess.agent, sess.profile_id.clone());
                card = card.child(t.small_button(&format!("Sign In to {}", s.login_label(sess)), move |s: &mut App| s.sign_in_for(agent, profile.clone())).key("turn-sign-in"));
            }
            card
        }
    })
}

/// A tool call's title on one line: a heredoc or a multi-line script shows its first line.
pub(crate) fn one_line(name: &str) -> String {
    let mut lines = name.trim().lines();
    let first = lines.next().unwrap_or("").trim_end();
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first.to_string()
    }
}

/// "Ran 3 commands, read 2 files, used 1 tool".
pub(crate) fn activity_title(calls: &[&Event]) -> String {
    let count = |kinds: &[&str]| calls.iter().filter(|e| e.payload["source"] != "mcp" && kinds.contains(&e.payload["kind"].as_str().unwrap_or(""))).count();
    let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    let mut parts = vec![];
    let mut known = 0;
    for (kinds, verb, one, many) in [
        (&["execute"][..], "ran", "command", "commands"),
        (&["read"][..], "read", "file", "files"),
        (&["edit", "delete", "move"][..], "edited", "file", "files"),
        (&["search"][..], "ran", "search", "searches"),
        (&["fetch"][..], "opened", "page", "pages"),
    ] {
        let n = count(kinds);
        known += n;
        if n > 0 {
            parts.push(format!("{verb} {}", plural(n, one, many)));
        }
    }
    let other = calls.len() - known;
    if other > 0 {
        parts.push(format!("used {}", plural(other, "tool", "tools")));
    }
    let s = parts.join(", ");
    let mut cs = s.chars();
    cs.next().map(|c| c.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_else(|| "Thought".into())
}

/// A run of tool calls and thoughts. Two or more, with at least one call,
/// fold into a single line ("Ran 7 commands, edited 2 files") that opens to
/// show each step, as the iPhone app does; while a call runs, the line says
/// what it is doing. A lone call or thought shows as it is.
fn activity(s: &App, sess: &Session, run: &[(&Event, Option<i64>)], results: &HashMap<&str, &Event>, t: &Theme, k: &Kit) -> Vec<El> {
    let each = |&(e, next): &(&Event, Option<i64>)| event_row(s, sess, e, next, results, false, t, k).map(|r| r.key(format!("ev-{}", e.seq)));
    let calls: Vec<&Event> = run.iter().map(|(e, _)| *e).filter(|e| e.kind == EventType::ToolCall).collect();
    if run.len() < 2 || calls.is_empty() {
        return run.iter().filter_map(each).collect();
    }
    let mac = t.mac();
    let key = format!("act-{}", run[0].0.seq);
    let open = s.expanded.contains(&key);
    let title = activity_title(&calls);
    let running = calls.iter().rev().find(|e| !results.contains_key(e.payload["tool_call_id"].as_str().unwrap_or("")));
    let size = if mac { 12.0 } else { 13.5 };
    let (lead, label) = match running {
        Some(e) => (
            icon(&ic::SPINNER, 13.0).color(t.text2).looping(rune::LoopSpec::rotation(0.9)),
            text(clip(&one_line(&str_of(&e.payload["name"])), 140)).font(TextStyle::new(t.fs_mono * 0.9, 400.0).mono()),
        ),
        None => (icon(&ic::STEPS, 14.0).color(t.text2), text(title.clone()).font(TextStyle::new(size, 400.0))),
    };
    let k2 = key.clone();
    let head = row()
        .w_full()
        .gap(if mac { 6.0 } else { 8.0 })
        .center_y()
        .py(2.0)
        .role("button")
        .label(title)
        .help(if open { "Hide the steps" } else { "Show each step" })
        .focusable(true)
        .on_press(move |s: &mut App| {
            if !s.expanded.remove(&k2) {
                s.expanded.insert(k2.clone());
            }
        })
        .child(lead)
        .child(label.color(t.text2).truncate().shrink().min_w(0.0))
        .child(icon(if open { &ic::CHEVRON_D } else { &ic::CHEVRON_R }, 10.0).color(t.text3));
    let mut c = col().key(key).w_full().gap(6.0).child(head);
    if open {
        // Stretched to the line, not `w_full`: with its margin that would end past the column.
        let steps = run.iter().filter_map(each).fold(col().gap(2.0), |c, r| c.child(r));
        c = c.child(steps.ml(6.0).pl(10.0).border_sides([0.0, 0.0, 0.0, 1.0], Color::WHITE.alpha(0.1)));
    }
    vec![c]
}

fn tool_call(s: &App, e: &Event, results: &HashMap<&str, &Event>, t: &Theme) -> El {
    let mac = t.mac();
    let p = &e.payload;
    let cid = str_of(&p["tool_call_id"]);
    let res = results.get(cid.as_str());
    let status = res.map(|r| str_of(&r.payload["status"])).unwrap_or_else(|| "running".into());
    let mcp = p["source"] == "mcp";
    let name = if mcp { format!("{} · {}", str_of(&p["connector_name"]), str_of(&p["name"])) } else { str_of(&p["name"]) };
    let kind_icon: &'static rune::Icon = match p["kind"].as_str().unwrap_or("") {
        _ if mcp => &ic::PLUG_SM,
        "edit" | "delete" | "move" | "read" => &ic::DOC,
        "fetch" => &ic::GLOBE,
        "search" => &ic::SEARCH,
        _ => &ic::TERMINAL,
    };
    let dur = res.and_then(|r| secs(e.ts, r.ts));
    // The session's approval mode let it run: a small bolt, named on hover.
    let unasked = res.is_some_and(|r| r.payload["ran_without_asking"] == true);
    let bolt = || icon(&ic::BOLT, if mac { 10.0 } else { 11.0 }).color(t.warn).key(format!("unasked-{cid}")).help("Ran without asking").label("Ran without asking");
    let open = s.expanded.contains(&cid);
    let toggle = cid.clone();
    let (mark, mark_c): (El, Color) = match status.as_str() {
        "completed" => (icon(&ic::CHECK, 14.0), t.ok),
        "running" | "pending" | "in_progress" => (icon(&ic::SPINNER, 13.0).looping(rune::LoopSpec::rotation(0.9)), t.text2),
        _ => (icon(&ic::CROSS, 13.0), t.danger),
    };
    let word = match status.as_str() {
        "completed" => "Passed",
        "running" | "pending" | "in_progress" => "Running",
        "denied" => "Denied",
        _ => "Failed",
    };
    let mono_name = text(clip(&one_line(&name), 140)).font(TextStyle::new(t.fs_mono, 400.0).mono()).color(t.text).truncate();
    let mut head = row()
        .w_full()
        .center_y()
        .role("button")
        .label(format!("Tool call {name}, {status}"))
        .focusable(true)
        .hover(Color::WHITE.alpha(0.03))
        .on_press(move |s: &mut App| {
            if !s.expanded.remove(&toggle) {
                s.expanded.insert(toggle.clone());
            }
        });
    if mac {
        head = head
            .gap(9.0)
            .px(12.0)
            .py(if open { 7.0 } else { 5.0 })
            .child(icon(if open { &ic::CHEVRON_D } else { &ic::CHEVRON_R }, 10.0).color(t.text2))
            .child(icon(kind_icon, 14.0).color(t.text2))
            .child(mono_name.shrink().min_w(0.0))
            .child(el().grow(1.0));
        if unasked {
            head = head.child(bolt());
        }
        if let Some(d) = &dur {
            head = head.child(text(d.clone()).font(TextStyle::new(11.0, 400.0)).color(t.text3));
        }
        head = head.child(mark.color(mark_c));
    } else {
        let sub = match &dur {
            Some(d) => format!("{word} · {d}"),
            None => word.to_string(),
        };
        // A quiet line, not a card: a long session reads as prompts and replies at a glance.
        // Only a denial stands out: a failed call (a grep with no match) is routine.
        let tone = if word == "Denied" { t.warn } else { t.text3 };
        head = head
            .gap(8.0)
            .px(10.0)
            .py(if open { 6.0 } else { 3.0 })
            .radius(t.row_radius)
            .child(icon(kind_icon, 13.0).color(t.text3))
            .child(mono_name.font(TextStyle::new(t.fs_mono * 0.9, 400.0).mono()).color(t.text2).shrink().min_w(0.0))
            .child(text(sub).font(t.font_small()).color(tone))
            .child(if unasked { bolt() } else { el() })
            .child(el().grow(1.0))
            .child(icon(if open { &ic::CHEVRON_UP } else { &ic::CHEVRON_DOWN }, 11.0).color(t.text3));
    }
    let mut c = col().w_full().radius(t.card_radius).clip_rounded(t.card_radius).child(head);
    let saved = crate::memory::saved_revision(p, res.copied());
    // A card with a surface of its own in both looks: a step you can open, not a line of text.
    c = c.fill(Color::WHITE.alpha(0.05)).border(if mac { 0.5 } else { 1.0 }, Color::WHITE.alpha(0.08));
    c = t.elevate(c, 1);
    if let Some(id) = &saved {
        c = c.child(crate::memory::undo_line(s, id, t));
    }
    if open {
        let args = match &p["arguments"] {
            Value::Null => String::new(),
            v => serde_json::to_string_pretty(v).unwrap_or_default(),
        };
        let mut body = col().w_full().gap(8.0).pl(if mac { 42.0 } else { 42.0 }).pr(14.0).pt(10.0).pb(12.0).fill(t.code_bg).border_sides([if mac { 0.5 } else { 1.0 }, 0.0, 0.0, 0.0], if mac { t.sep } else { Color::BLACK.alpha(0.25) });
        let output = res.map(|r| str_of(&r.payload["output"])).unwrap_or_default();
        let is_command = p["kind"] == "execute";
        if !args.is_empty() && !(is_command && !output.is_empty()) {
            body = body.child(pre(t, clip(&args, 4000)));
        }
        if !output.is_empty() {
            body = body.child(pre(t, clip(&output, 8000)));
        }
        if res.is_some_and(|r| r.payload["sandbox_denied"] == true) {
            body = body.child(text("Blocked by the sandbox").font(TextStyle::new(t.fs_small, MEDIUM)).color(t.warn));
        }
        c = c.child(body);
    }
    c
}

/// An agent asking to install a tool on this computer (the host's own
/// `install_tool`): the summary, why, the exact command, and where it runs.
/// The sandbox wants a host it may not reach; its connection waits for the
/// answer. Allow is for this session; Always Allow also adds the host to the
/// workspace's network rules.
fn network_card(s: &App, sess: &Session, agent: &str, pending: &PendingApproval, t: &Theme) -> El {
    let mac = t.mac();
    let host = pending.arguments["host"].as_str().unwrap_or_default().to_string();
    let port = pending.arguments["port"].as_u64().and_then(|n| u16::try_from(n).ok()).unwrap_or(443);
    let shown = if port == 443 { host.clone() } else { format!("{host}:{port}") };
    let ws_name = s.workspace(&sess.workspace_id).map(|w| w.name.clone()).unwrap_or_else(|| "this workspace".into());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mins = ((pending.expires_at - now) / 60_000).max(0);
    let expires = if mins >= 1 { format!("expires in {mins} min") } else { "expires soon".into() };
    let sub = format!("{agent} is waiting to connect · not in {}'s network rules · {expires}", clip(&ws_name, 24));
    let aid = pending.approval_id.clone();
    let (a1, a2, a3) = (aid.clone(), aid.clone(), aid);
    let deny = t.button("Deny", Btn::Default, Some(&keys(s.look, Cmd::Deny)), move |s| s.respond(&a2, false)).key("deny");
    let approve = t.button("Allow", Btn::Primary, Some(&keys(s.look, Cmd::Approve)), move |s| s.respond(&a1, true)).key("approve").help("Let this session reach it");
    let (deny, approve) = if mac { (deny, approve) } else { (deny.px(18.0), approve.px(18.0)) };
    let mut head = row().w_full().gap(10.0).center_y();
    if mac {
        head = head.child(row().size(28.0, 28.0).radius(7.0).center().fill(t.warn.alpha(0.18)).child(icon(&ic::GLOBE, 15.0).color(t.warn)));
    }
    head = head.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(if mac { 1.0 } else { 2.0 })
            .child(text(format!("Reach {shown}?")).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).wrap_anywhere())
            .child(text(sub).font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0)).color(t.text2).wrap_anywhere()),
    );
    let mut card = col()
        .key("approval-card")
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .radius(t.card_radius)
        .padding(if mac { 14.0 } else { 16.0 })
        .label(format!("{agent} asks to reach {shown}"))
        .child(head);
    card = if mac {
        card.px(16.0).fill(Color::WHITE.alpha(0.05)).border(0.5, t.warn.alpha(0.45)).box_shadow(rune::Shadow { spread: 3.0, color: t.warn.alpha(0.08), ..Default::default() })
    } else {
        card.fill(t.card).box_shadow(rune::Shadow { spread: 1.0, inset: true, color: t.warn.alpha(0.6), ..Default::default() })
    };
    card = card.child(
        text("Anything this session sends there leaves your computer. Allow it if it's a service you expected the agent to use.")
            .font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0))
            .color(t.text2)
            .wrap_anywhere(),
    );
    let mut buttons = row().w_full().gap(if mac { 8.0 } else { 10.0 }).center_y();
    // Only the host's own app (admin) may change a workspace's rules; a paired
    // desktop can only allow the host for this session.
    if s.admin {
        let ws = sess.workspace_id.clone();
        let label = format!("Always Allow in {}", clip(&ws_name, 24));
        let always = move |s: &mut App| {
            s.act("Allow host", m::WORKSPACE_UPDATE, json!({"workspace_id": ws, "add_custom_host": if port == 443 { host.clone() } else { format!("{host}:{port}") }}), Refresh::Workspaces);
            s.respond(&a3, true);
        };
        let b = if mac {
            t.button(&label, Btn::Default, None, always)
        } else {
            row()
                .h(34.0)
                .px(14.0)
                .center_y()
                .radius(t.btn_radius)
                .role("button")
                .label(label.clone())
                .focusable(true)
                .hover(Color::WHITE.alpha(0.07))
                .press(Color::WHITE.alpha(0.12))
                .on_press(always)
                .child(text(label).font(TextStyle::new(14.0, MEDIUM)).color(t.text))
        };
        buttons = buttons.child(b.key("approve-always").help("Allow it, and add it to this workspace's network rules for every session"));
    }
    card.child(buttons.child(el().grow(1.0)).child(deny).child(approve))
}

fn install_card(s: &App, agent: &str, pending: &PendingApproval, t: &Theme) -> El {
    let mac = t.mac();
    let a = &pending.arguments;
    let command = a["command"].as_str().unwrap_or_default().to_string();
    let reason = a["reason"].as_str().unwrap_or_default().trim().to_string();
    let title = pending.summary.clone().unwrap_or_else(|| format!("Run {command}"));
    // The host says what the button does and what to watch for; older
    // hosts only ever asked to install.
    let approve_label = a["approve_label"].as_str().unwrap_or("Install").to_string();
    let note = a["note"].as_str().unwrap_or("The package manager may run the package's install scripts with your permissions. Install only what you expected.").to_string();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mins = ((pending.expires_at - now) / 60_000).max(0);
    let expires = if mins >= 1 { format!("expires in {mins} min") } else { "expires soon".into() };
    // An automation an agent proposes: only its check (if it has one) runs as the user,
    // and one with a check or pre-approved tools is the desktop's to approve.
    let proposal = pending.tool == "create_automation";
    let sub = match (proposal, command.is_empty()) {
        (true, true) => format!("{agent} asks · {expires}"),
        (true, false) => format!("{agent} asks · its check runs as you, outside the sandbox · {expires}"),
        _ => format!("{agent} asks · runs as you, outside the sandbox · {expires}"),
    };
    let aid = pending.approval_id.clone();
    let (a1, a2) = (aid.clone(), aid);
    let deny = t.button("Deny", Btn::Default, Some(&keys(s.look, Cmd::Deny)), move |s| s.respond(&a2, false)).key("deny");
    let approve = t.button(&approve_label, Btn::Primary, Some(&keys(s.look, Cmd::Approve)), move |s| s.respond(&a1, true)).key("approve");
    let (deny, approve) = if mac { (deny, approve) } else { (deny.px(18.0), approve.px(18.0)) };
    let mut head = row().w_full().gap(10.0).center_y();
    if mac {
        head = head.child(row().size(28.0, 28.0).radius(7.0).center().fill(t.warn.alpha(0.18)).child(icon(if proposal { &ic::CLOCK } else { &ic::TERMINAL }, 15.0).color(t.warn)));
    }
    head = head.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(if mac { 1.0 } else { 2.0 })
            .child(text(title).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).wrap_anywhere())
            .child(text(sub).font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0)).color(t.text2).wrap_anywhere()),
    );
    let mut card = col()
        .key("approval-card")
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .radius(t.card_radius)
        .padding(if mac { 14.0 } else { 16.0 })
        .label(if proposal { format!("{agent} asks to create an automation") } else { format!("{agent} asks to run {command} on this computer") })
        .child(head);
    card = if mac {
        card.px(16.0).fill(Color::WHITE.alpha(0.05)).border(0.5, t.warn.alpha(0.45)).box_shadow(rune::Shadow { spread: 3.0, color: t.warn.alpha(0.08), ..Default::default() })
    } else {
        card.fill(t.card).box_shadow(rune::Shadow { spread: 1.0, inset: true, color: t.warn.alpha(0.6), ..Default::default() })
    };
    if !reason.is_empty() {
        card = card.child(text(format!("“{reason}”")).font(t.font()).color(t.text).wrap_anywhere());
    }
    // What will be posted (a pull request's description), as the user reads it.
    if let Some(details) = a["details"].as_str().map(str::trim).filter(|d| !d.is_empty()) {
        card = card.child(
            col()
                .w_full()
                .px(11.0)
                .py(9.0)
                .radius(t.box_radius)
                .border(0.5, t.text2.alpha(0.3))
                .child(text(details.to_string()).font(t.font()).color(t.text).wrap_anywhere()),
        );
    }
    let mut box_ = col().w_full().px(11.0).py(9.0).radius(t.box_radius).fill(Color::BLACK.alpha(0.25)).child(pre(t, format!("$ {command}")));
    // Where a push or fetch really goes. The command only names the remote,
    // and a repository's git settings can point that name somewhere else, so
    // the host resolves it and we show the answer.
    if let Some(url) = a["url"].as_str().map(str::trim).filter(|u| !u.is_empty()) {
        let remote = a["remote"].as_str().unwrap_or("remote");
        box_ = box_.child(pre(t, format!("{remote} → {url}")).color(t.text2).key("approval-url"));
    }
    // An automation without a check runs no command.
    if !command.is_empty() {
        card = card.child(box_);
    }
    card = card.child(
        text(note)
            .font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0))
            .color(t.text2)
            .wrap_anywhere(),
    );
    let mut buttons = row().w_full().gap(if mac { 8.0 } else { 10.0 }).center_y();
    // Settings can let this tool run without asking: offer that here, set apart from the
    // primary at the leading end, as a plain button (a flat one on GNOME).
    if s.can_stop_asking(pending) {
        let a3 = pending.approval_id.clone();
        // A command names what it stops asking for ("gh pr edit"): that prefix, not every command.
        let rule = crate::model::allow_rule(pending).filter(|_| pending.tool == "run_command").map(|r| r.join(" "));
        let label = match &rule {
            Some(r) => format!("Always Allow \u{201c}{r}\u{201d}"),
            None => "Approve and Don't Ask Again".to_string(),
        };
        let label = label.as_str();
        let help = match (pending.tool.as_str(), &rule) {
            ("run_command", Some(r)) => format!("Run this, and let agents run {r} commands without asking"),
            ("create_pull_request", _) => "Open this pull request, and let agents open pull requests without asking".into(),
            ("git_push", _) => "Push this branch, and let agents push without asking (a force-push still asks)".into(),
            _ => "Approve this, and don't ask again".into(),
        };
        let b = if mac {
            t.button(label, Btn::Default, None, move |s| s.approve_and_stop_asking(&a3))
        } else {
            row()
                .h(34.0)
                .px(14.0)
                .center_y()
                .radius(t.btn_radius)
                .role("button")
                .label(label)
                .focusable(true)
                .hover(Color::WHITE.alpha(0.07))
                .press(Color::WHITE.alpha(0.12))
                .on_press(move |s: &mut App| s.approve_and_stop_asking(&a3))
                .child(text(label).font(TextStyle::new(14.0, MEDIUM)).color(t.text))
        };
        buttons = buttons.child(b.key("approve-always").help(help));
    }
    card.child(buttons.child(el().grow(1.0)).child(deny).child(approve))
}

/// A structured choice or multi-question card from an agent (`agenthost__ask_decision`),
/// rendered inline in the session transcript or above the composer.
/// Visually distinct from host approvals (blue accent, pure prompt reply — zero host privilege).
fn decision_card(s: &App, d: &AgentDecision, t: &Theme) -> El {
    let mac = t.mac();
    let badge_h = 20.0;
    let badge_label = if !d.questions.is_empty() {
        format!("Agent questions ({})", d.questions.len())
    } else if d.multi_select {
        "Multi-select choice".to_string()
    } else {
        "Agent choice".to_string()
    };
    let badge = row()
        .h(badge_h)
        .px(8.0)
        .center()
        .radius(badge_h / 2.0)
        .fill(t.accent.alpha(0.15))
        .border(0.5, t.accent.alpha(0.35))
        .child(text(badge_label).font(TextStyle::new(10.5, MEDIUM)).color(t.accent_text));

    let header = col()
        .w_full()
        .gap(5.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(badge)
                .child(t.small("Pure prompt reply · no host privilege")),
        )
        .child(text(&d.title).font(TextStyle::new(t.fs + 2.0, MEDIUM)).color(t.text).wrap())
        .child(text(&d.summary).font(t.font_small()).color(t.text2).wrap());

    let mut body = col().w_full().gap(10.0);
    if !d.questions.is_empty() {
        for (qi, q) in d.questions.iter().enumerate() {
            let key = format!("{}:{}", d.decision_id, q.id);
            let mut q_head = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(format!("{}. {}", qi + 1, q.prompt))
                        .font(TextStyle::new(t.fs, MEDIUM))
                        .color(t.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                );
            if q.multi_select {
                q_head = q_head.child(t.faint("Select any"));
            }
            let opts = decision_options_list(
                s,
                &d.decision_id,
                &key,
                &q.options,
                q.multi_select,
                q.allow_other,
                t,
            );
            let mut q_col = col().w_full().gap(6.0).child(q_head).child(opts);
            if qi + 1 < d.questions.len() {
                q_col = q_col.pb(8.0).border_sides([0.0, 0.0, if mac { 0.5 } else { 1.0 }, 0.0], t.sep);
            }
            body = body.child(q_col);
        }
    } else {
        body = body.child(decision_options_list(
            s,
            &d.decision_id,
            &d.decision_id,
            &d.options,
            d.multi_select,
            d.allow_other,
            t,
        ));
    }

    let note = t
        .field(&s.decision_note, "Optional note…", |s: &mut App| &mut s.decision_note)
        .key("decision-note")
        .grow(1.0)
        .min_w(0.0);

    let d_defer = d.clone();
    let d_confirm = d.clone();
    let confirm_label = if !d.questions.is_empty() {
        "Send Answers"
    } else if d.multi_select {
        "Confirm Selection"
    } else {
        "Confirm Choice"
    };

    let actions = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            t.button("Defer", Btn::Default, None, move |s: &mut App| {
                s.answer_decision_full(&d_defer, true);
            })
            .key(format!("decision-defer-{}", d.decision_id)),
        )
        .child(note)
        .child(
            t.button(confirm_label, Btn::Primary, None, move |s: &mut App| {
                s.answer_decision_full(&d_confirm, false);
            })
            .key(format!("decision-confirm-{}", d.decision_id)),
        );

    t.elevate(
        col()
            .key(format!("decision-card-{}", d.decision_id))
            .w_full()
            .padding(14.0)
            .gap(10.0)
            .radius(t.card_radius)
            .fill(t.boxed)
            .border(1.0, t.accent.alpha(0.35))
            .child(header)
            .child(body)
            .child(actions),
        1,
    )
}

fn decision_checkbox(checked: bool, t: &Theme) -> El {
    row()
        .size(16.0, 16.0)
        .center()
        .radius(4.0)
        .fill(if checked { t.accent } else { Color::TRANSPARENT })
        .border(if checked { 0.0 } else { 1.2 }, if checked { t.accent } else { t.text3 })
        .child(if checked { icon(&ic::CHECK, 10.0).color(Color::WHITE) } else { el() })
}

fn decision_options_list(
    s: &App,
    decision_id: &str,
    state_key: &str,
    options: &[DecisionOption],
    multi_select: bool,
    allow_other: bool,
    t: &Theme,
) -> El {
    let selected_ids = s.decision_selected_ids(state_key, options, multi_select, allow_other);
    let mut opts = col().w_full().gap(6.0);
    for (i, opt) in options.iter().enumerate() {
        let selected = selected_ids.iter().any(|x| x == &opt.id);
        let sk = state_key.to_string();
        let oid = opt.id.clone();
        let opts_clone = options.to_vec();
        let indicator = if multi_select {
            decision_checkbox(selected, t)
        } else {
            t.radio(selected, true)
        };
        let mut title_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(indicator)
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
        // Keep legacy single-question key `decision-opt-{did}-{oid}` intact for existing tests.
        let opt_key = if state_key == decision_id {
            format!("decision-opt-{decision_id}-{}", opt.id)
        } else {
            format!("decision-opt-{state_key}-{}", opt.id)
        };
        let mut opt_card = col()
            .key(opt_key)
            .w_full()
            .padding(10.0)
            .gap(5.0)
            .radius(t.box_radius)
            .fill(if selected { t.accent.alpha(0.10) } else { t.card })
            .border(if selected { 1.5 } else { 0.5 }, if selected { t.accent } else { t.card_border })
            .hover(t.row_hover)
            .role(if multi_select { "checkbox" } else { "radio" })
            .checked(selected)
            .label(format!("Option {}: {}", i + 1, opt.label))
            .focusable(true)
            .on_press(move |s: &mut App| {
                s.decision_toggle_option(&sk, &oid, multi_select, &opts_clone);
            })
            .child(title_row);
        if !opt.summary.is_empty() {
            opt_card = opt_card.child(text(&opt.summary).font(t.font_small()).color(t.text2).wrap());
        }
        if !opt.impact.is_empty() || !opt.files.is_empty() {
            let mut chips = row().w_full().gap(6.0).flex_wrap();
            for tag in opt.impact.iter().take(4) {
                chips = chips.child(
                    row()
                        .px(6.0)
                        .py(2.0)
                        .radius(t.btn_radius)
                        .fill(t.control)
                        .child(text(tag).font(TextStyle::new(10.5, 400.0)).color(t.text2)),
                );
            }
            for path in opt.files.iter().take(4) {
                let p_open = path.clone();
                let short = path.rsplit('/').next().unwrap_or(path);
                chips = chips.child(
                    row()
                        .px(6.0)
                        .py(2.0)
                        .gap(4.0)
                        .center_y()
                        .radius(t.btn_radius)
                        .fill(t.accent.alpha(0.10))
                        .role("button")
                        .label(format!("Open {path}"))
                        .help(path.clone())
                        .hover(t.accent.alpha(0.18))
                        .on_press(move |s: &mut App| s.open_file(&p_open))
                        .child(icon(&ic::DOC, 10.5).color(t.accent_text))
                        .child(text(short).font(TextStyle::new(10.5, 400.0).mono()).color(t.accent_text)),
                );
            }
            opt_card = opt_card.child(chips);
        }
        opts = opts.child(opt_card);
    }

    if allow_other {
        let other_on = s.decision_other_active.contains(state_key);
        let sk_toggle = state_key.to_string();
        let sk_edit = state_key.to_string();
        let indicator = if multi_select {
            decision_checkbox(other_on, t)
        } else {
            t.radio(other_on, true)
        };
        let mut other_card = col()
            .key(format!("decision-other-{state_key}"))
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .radius(t.box_radius)
            .fill(if other_on { t.accent.alpha(0.10) } else { t.card })
            .border(if other_on { 1.5 } else { 0.5 }, if other_on { t.accent } else { t.card_border })
            .hover(t.row_hover)
            .role(if multi_select { "checkbox" } else { "radio" })
            .checked(other_on)
            .label("Other")
            .focusable(true)
            .on_press(move |s: &mut App| s.decision_toggle_other(&sk_toggle, multi_select))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(indicator)
                    .child(text("Other…").font(TextStyle::new(t.fs, MEDIUM)).color(t.text)),
            );
        if other_on {
            let empty_edit = rune::TextEdit::new("");
            let edit_ref = s.decision_other_text.get(state_key).unwrap_or(&empty_edit);
            let input = rune::text_input(edit_ref, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.35).round()))
                .single_line()
                .key(format!("decision-other-input-{state_key}"))
                .label("Custom answer")
                .w_full()
                .color(t.text)
                .placeholder("Write your own answer…", t.text3)
                .caret(t.text, t.accent.alpha(0.35))
                .on_edit(move |s: &mut App| {
                    s.decision_other_text
                        .entry(sk_edit.clone())
                        .or_insert_with(|| rune::TextEdit::new(""))
                });
            let mut field = row()
                .w_full()
                .h(if t.mac() { 26.0 } else { 34.0 })
                .px(8.0)
                .center_y()
                .radius(t.btn_radius)
                .fill(t.field)
                .child(input);
            if t.mac() {
                field = field.border(0.5, t.field_border);
            }
            other_card = other_card.child(field);
        }
        opts = opts.child(other_card);
    }

    opts
}

/// Compact historical summary card once a structured agent decision is resolved.
fn resolved_decision_card(s: &App, session_id: &str, req: &Event, res: &Event, t: &Theme) -> El {
    let mac = t.mac();
    let rp = &res.payload;
    let title = req.payload["title"]
        .as_str()
        .or(rp["title"].as_str())
        .unwrap_or("Agent choice");
    let deferred = rp["deferred"] == true;
    let timed_out = rp["timed_out"] == true;
    let withdrawn = rp["withdrawn"] == true;

    let mut summary_lines: Vec<String> = Vec::new();
    let mut rows_el = col().w_full().gap(4.0);
    if withdrawn {
        rows_el = rows_el.child(t.faint("Withdrawn by the agent"));
        summary_lines.push("Withdrawn by the agent".into());
    } else if timed_out {
        rows_el = rows_el.child(t.faint("Timed out without a response"));
        summary_lines.push("Timed out".into());
    } else if deferred {
        rows_el = rows_el.child(t.small("Deferred"));
        summary_lines.push("Deferred".into());
    } else if let Some(arr) = rp["answers"].as_array().filter(|a| !a.is_empty()) {
        for a in arr {
            let prompt = a["prompt"].as_str().unwrap_or("");
            let mut picks: Vec<String> = a["option_labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            if let Some(other) = a["other"].as_str().filter(|s| !s.is_empty()) {
                picks.push(other.to_string());
            }
            let val = if picks.is_empty() { "No selection".to_string() } else { picks.join(", ") };
            summary_lines.push(format!("- **{prompt}**: {val}"));
            rows_el = rows_el.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_start()
                    .child(text(prompt).font(t.font_small()).color(t.text2).w(180.0).shrink().wrap_anywhere())
                    .child(text(val).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text).grow(1.0).min_w(0.0).wrap_anywhere()),
            );
        }
    } else {
        let labels: Vec<String> = rp["option_labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let chosen = if !labels.is_empty() {
            labels
        } else if let Some(one) = rp["option_label"].as_str().or(rp["option_id"].as_str()) {
            vec![one.to_string()]
        } else {
            vec!["Answered".to_string()]
        };
        summary_lines.push(format!("Chosen: {}", chosen.join(", ")));
        let mut pills = row().w_full().gap(6.0).flex_wrap();
        for lbl in chosen {
            pills = pills.child(
                row()
                    .h(22.0)
                    .px(8.0)
                    .center()
                    .radius(11.0)
                    .fill(t.ok.alpha(0.14))
                    .child(text(lbl).font(TextStyle::new(11.5, MEDIUM)).color(t.ok)),
            );
        }
        rows_el = rows_el.child(pills);
    }

    if let Some(note) = rp["note"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
        summary_lines.push(format!("Note: {note}"));
        rows_el = rows_el.child(text(format!("“{note}”")).font(t.font_small()).color(t.text2).wrap_anywhere());
    }

    let pinned = s.find_message_pin(session_id, req.seq, None).is_some();
    let sid_pin = session_id.to_string();
    let req_seq = req.seq;
    let pin_title = title.to_string();
    let pin_excerpt = format!("**{title}**\n\n{}", summary_lines.join("\n"));

    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(if deferred || timed_out || withdrawn { &ic::CLOCK } else { &ic::CHECK }, 13.0).color(if deferred || timed_out || withdrawn { t.text3 } else { t.ok }))
        .child(
            text(clip(title, 100))
                .font(TextStyle::new(t.fs, MEDIUM))
                .color(t.text)
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(
            crate::pins::pin_chip(
                pinned,
                if pinned { "Unpin choice" } else { "Pin choice" },
                t,
            )
            .key(format!("pin-decision-{}", req.seq))
            .group_opacity(if pinned { 0.9 } else { 0.0 }, 1.0)
            .on_press(move |s: &mut App| {
                s.toggle_message_pin(
                    &sid_pin,
                    req_seq,
                    None,
                    MessagePinKind::Decision,
                    Some(pin_title.clone()),
                    Some(pin_excerpt.clone()),
                );
            }),
        );

    col()
        .key(format!("decision-resolved-card-{}", req.seq))
        .w_full()
        .hover_group()
        .padding(if mac { 10.0 } else { 12.0 })
        .gap(6.0)
        .radius(t.card_radius)
        .fill(t.card)
        .border(if mac { 0.5 } else { 1.0 }, t.card_border)
        .child(head)
        .child(rows_el)
}

/// An approval waiting inline: what the agent wants, its arguments, Deny and Approve.
fn approval_card(s: &App, sess: &Session, e: &Event, t: &Theme) -> Option<El> {
    let mac = t.mac();
    let p = &e.payload;
    let aid = str_of(&p["approval_id"]);
    let pending = s.approvals.iter().find(|a| a.approval_id == aid);
    let conn = str_of(&p["connector_name"]);
    let tool = str_of(&p["tool"]);
    let Some(pending) = pending else {
        return Some(t.faint(format!("Asked to use {conn} · {tool}")));
    };
    let agent = s.login_label(sess);
    let agent_short = sess.agent.display_name();
    if pending.connector_id == BUILTIN_CONNECTOR_ID && tool == "network" {
        return Some(network_card(s, sess, &agent, pending, t));
    }
    if pending.connector_id == BUILTIN_CONNECTOR_ID {
        return Some(install_card(s, &agent, pending, t));
    }
    // What the connector says about the tool.
    let info = s.connectors.iter().find(|c| c.connector_id == pending.connector_id).and_then(|c| c.tools.iter().find(|x| x.name == tool));
    let kind = match info.map(|x| x.kind) {
        Some(ToolKind::Read) => if mac { "read tool" } else { "reads" },
        _ => if mac { "write tool" } else { "changes things" },
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mins = ((pending.expires_at - now) / 60_000).max(0);
    let expires = if mins >= 1 { format!("expires in {mins} min") } else { "expires soon".into() };
    let sub = if mac { format!("{tool} · {kind} · asks every time · {expires}") } else { format!("{tool} · {kind} · {expires}") };
    let args = arg_lines(if p["arguments"].is_null() { &pending.arguments } else { &p["arguments"] });
    let (a1, a2) = (aid.clone(), aid.clone());
    let deny = t.button("Deny", Btn::Default, Some(&keys(s.look, Cmd::Deny)), move |s| s.respond(&a2, false)).key("deny");
    let approve = t.button("Approve", Btn::Primary, Some(&keys(s.look, Cmd::Approve)), move |s| s.respond(&a1, true)).key("approve");
    let (deny, approve) = if mac { (deny, approve) } else { (deny.px(18.0), approve.px(18.0)) };
    let title = if mac { format!("{agent_short} wants to {} on {conn}", humanize(&tool)) } else {
        let h = humanize(&tool);
        let mut cs = h.chars();
        let cap = cs.next().map(|c| c.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default();
        format!("{cap} on {conn}?")
    };
    let mut head = row().w_full().gap(10.0).center_y();
    if mac {
        let logo = if conn.to_lowercase().contains("github") {
            row().size(28.0, 28.0).radius(7.0).center().fill(rune::color::hex("#24292f").unwrap_or(Color::BLACK)).child(icon(&ic::GITHUB, 16.0).color(Color::WHITE))
        } else {
            t.badge_letter(conn.chars().next().unwrap_or('?').to_ascii_uppercase(), rune::color::hex("#3a3a3c").unwrap_or(Color::BLACK), Color::WHITE, 28.0)
        };
        head = head.child(logo);
    }
    head = head.child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(if mac { 1.0 } else { 2.0 })
            .child(text(title).font(TextStyle::new(t.fs, MEDIUM)).color(t.text).wrap_anywhere())
            .child(text(sub).font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0)).color(t.text2).wrap_anywhere()),
    );
    let mut card = col()
        .key("approval-card")
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .radius(t.card_radius)
        .padding(if mac { 14.0 } else { 16.0 })
        .label(format!("{agent} asks to use {conn} {tool}"))
        .child(head);
    card = if mac {
        card.px(16.0).fill(Color::WHITE.alpha(0.05)).border(0.5, t.warn.alpha(0.45)).box_shadow(rune::Shadow { spread: 3.0, color: t.warn.alpha(0.08), ..Default::default() })
    } else {
        card.fill(t.card).box_shadow(rune::Shadow { spread: 1.0, inset: true, color: t.warn.alpha(0.6), ..Default::default() })
    };
    if !args.is_empty() {
        card = card.child(col().w_full().px(11.0).py(9.0).radius(t.box_radius).fill(Color::BLACK.alpha(0.25)).child(pre(t, clip(&args, 3000))));
    }
    Some(card.child(row().w_full().gap(if mac { 8.0 } else { 10.0 }).child(el().grow(1.0)).child(deny).child(approve)))
}
