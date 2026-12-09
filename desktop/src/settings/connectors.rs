//! Connectors settings page: remote MCP servers, built-in tools, OAuth, and tool policies.

use crate::bridge::Refresh;
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::App;
use crate::session::pre;
use crate::view::clip;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, TextStyle, Tx};
use serde_json::json;

use super::{
    check_row, filter_field, footnote, form_row, list_empty, list_heading, list_row, list_rows,
    local_only, passes, plain_group, popup_button, sub_text, title_block, trail, two_col,
    ws_name, Lay, ListPage,
};

fn policy_name(p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "Allow",
        ToolPolicy::Ask => "Ask Every Time",
        ToolPolicy::Disabled => "Off",
    }
}
fn policy_short(p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "Allow",
        ToolPolicy::Ask => "Ask",
        ToolPolicy::Disabled => "Off",
    }
}
fn policy_id(p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "auto",
        ToolPolicy::Ask => "ask",
        ToolPolicy::Disabled => "disabled",
    }
}
fn policy_of(id: &str) -> Option<ToolPolicy> {
    Some(match id {
        "auto" => ToolPolicy::Auto,
        "ask" => ToolPolicy::Ask,
        "disabled" => ToolPolicy::Disabled,
        _ => return None,
    })
}
fn next_policy(p: ToolPolicy) -> ToolPolicy {
    match p {
        ToolPolicy::Auto => ToolPolicy::Ask,
        ToolPolicy::Ask => ToolPolicy::Disabled,
        ToolPolicy::Disabled => ToolPolicy::Auto,
    }
}

/// Set a connector's policy: `which` is `read`, `write`, or a tool's name (`None` clears its
/// override).
fn set_policy(s: &mut App, cid: &str, which: &str, p: Option<ToolPolicy>) {
    let params = match which {
        "read" => json!({"connector_id": cid, "read_policy": p}),
        "write" => json!({"connector_id": cid, "write_policy": p}),
        tool => json!({"connector_id": cid, "tool_policies": {tool: p}}),
    };
    s.act("Set tool policy", m::CONNECTOR_UPDATE, params, Refresh::Connectors);
}

/// A pop-up picker for a policy: the native menu on macOS, else each press steps to the next.
fn pick_policy(s: &mut App, tx: &mut Tx, key: String, cid: String, which: String, current: ToolPolicy, can_reset: bool) {
    if rune::popup_menu_supported() {
        let mut menu = rune::PopupMenu::new();
        for p in [ToolPolicy::Auto, ToolPolicy::Ask, ToolPolicy::Disabled] {
            menu = menu.item(rune::PopupItem::new(policy_id(p), policy_name(p)).checked(p == current));
        }
        if can_reset {
            menu = menu.separator().item(rune::PopupItem::new("default", "Use the Default"));
        }
        tx.popup_menu(menu, key, move |s: &mut App, picked, _| match picked {
            Some("default") => set_policy(s, &cid, &which, None),
            Some(id) => set_policy(s, &cid, &which, policy_of(id)),
            None => {}
        });
    } else {
        set_policy(s, &cid, &which, Some(next_policy(current)));
    }
}

/// A service's icon from its `data:` URL, clipped to the badge's rounded square.
fn icon_badge(url: Option<&str>, size: f32) -> Option<El> {
    let px = crate::brand::data_url_pixels(url?)?;
    let r = (size * 0.24).round();
    Some(el().size(size, size).radius(r).clip_rounded(r).pixels(&px))
}

fn conn_badge(t: &Theme, c: &Connector, size: f32) -> El {
    if let Some(b) = icon_badge(c.icon.as_deref(), size) {
        return b;
    }
    if c.name.to_lowercase().contains("github") || c.url.contains("github") {
        return row().size(size, size).radius((size * 0.24).round()).center().fill(rune::color::hex("#24292f").unwrap_or(Color::BLACK)).child(icon(&ic::GITHUB, size * 0.6).color(Color::WHITE));
    }
    let palette = ["#4b3a8c", "#0f766e", "#9a3412", "#1d4ed8", "#7e22ce"];
    let i = c.name.bytes().map(|b| b as usize).sum::<usize>() % palette.len();
    t.badge_letter(c.name.chars().next().unwrap_or('?').to_ascii_uppercase(), rune::color::hex(palette[i]).unwrap_or(Color::BLACK), Color::WHITE, size)
}

fn conn_status(s: &App, c: &Connector) -> (String, bool) {
    if s.signing_in.contains_key(&c.connector_id) {
        return ("Waiting for the browser…".into(), true);
    }
    let n = c.tools.len();
    match c.status.as_str() {
        "ok" if c.auth == ConnectorAuth::None => (format!("No sign-in · {n} tools"), false),
        "ok" => (format!("Signed in · {n} tools"), false),
        "needs_sign_in" => ("Sign-in needed".into(), true),
        "error" => ("Error".into(), true),
        _ => ("Checking…".into(), false),
    }
}

/// The word at the end of a connector's row, and whether it wants attention.
fn conn_trail(s: &App, c: &Connector) -> (String, bool) {
    if s.signing_in.contains_key(&c.connector_id) {
        return ("Waiting…".into(), true);
    }
    match c.status.as_str() {
        "needs_sign_in" => ("Sign in".into(), true),
        "error" => ("Error".into(), true),
        _ if c.delivery_mode == McpDeliveryMode::ForceLazy => ("Lazy".into(), false),
        _ if c.schema_tokens >= 2_500 => (format!("~{}", crate::home::compact_tokens(c.schema_tokens)), true),
        _ if c.schema_tokens > 0 => (format!("~{}", crate::home::compact_tokens(c.schema_tokens)), false),
        _ => (c.tools.len().to_string(), false),
    }
}

pub(super) fn connectors(s: &App, t: &Theme, l: Lay) -> ListPage {
    let mac = t.mac();
    let selected = s.sel_conn.clone().filter(|id| s.connectors.iter().any(|c| &c.connector_id == id)).or_else(|| s.connectors.first().map(|c| c.connector_id.clone()));
    let builtins = s.conn_builtins && !s.builtins.is_empty();
    let h = if mac { 32.0 } else { 40.0 };
    let shown: Vec<&Connector> = s.connectors.iter().filter(|c| passes(&s.conn_filter, &c.name)).collect();
    // What wants you first, then what is on, then what is off.
    let part = |c: &Connector| if conn_trail(s, c).1 { 0 } else { 1 + !c.enabled as usize };
    let mut rows = list_rows();
    for (i, name) in ["Needs you", "On", "Off"].into_iter().enumerate() {
        let of: Vec<&Connector> = shown.iter().copied().filter(|c| part(c) == i).collect();
        if of.is_empty() {
            continue;
        }
        rows = rows.child(list_heading(t, format!("{name} · {}", of.len())));
        for c in of {
            let on = !s.adding_connector && !builtins && selected.as_deref() == Some(c.connector_id.as_str());
            let (word, warn) = conn_trail(s, c);
            let id = c.connector_id.clone();
            let mut r = list_row(t, format!("conn-{}", c.connector_id), on, h, conn_badge(t, c, 20.0), &c.name, trail(t, on, word, warn), move |s| {
                if s.sel_conn.as_deref() != Some(id.as_str()) {
                    s.renaming = None;
                    s.rename_error = None;
                    s.tool_filter.clear();
                }
                s.sel_conn = Some(id.clone());
                s.conn_builtins = false;
                s.close_add_connector();
            });
            if i == 2 && !on {
                r = r.opacity(0.55);
            }
            rows = rows.child(r);
        }
    }
    if shown.is_empty() {
        rows = rows.child(list_empty(t, &s.conn_filter, "No connectors yet."));
    }
    // The host's own tools were a section under the page: a row of their own now.
    let pinned = (!s.builtins.is_empty()).then(|| {
        let badge = row().size(20.0, 20.0).radius(5.0).center().fill(Color::WHITE.alpha(0.12)).child(icon(&ic::TAB_GENERAL, 13.0).color(t.text));
        list_row(t, "conn-builtins".into(), builtins, h, badge, if mac { "Built-in tools" } else { "Built-in Tools" }, trail(t, builtins, s.builtins.len().to_string(), false), |s| {
            s.close_add_connector();
            s.renaming = None;
            s.rename_error = None;
            s.conn_builtins = true;
        })
    });
    let head = if s.admin { t.icon_button(&ic::PLUS, 14.0, "Add a Connector…", |s, _| s.open_add_connector()).key("conn-add") } else { el() };
    let note = (!s.admin).then(|| footnote(t, "Connectors are added on the host's own computer."));
    let chosen = selected.as_ref().and_then(|id| s.connectors.iter().find(|c| &c.connector_id == id));
    let (title, actions, body) = match chosen {
        _ if builtins => (title_block(t, if mac { "Built-in tools" } else { "Built-in Tools" }, Some(sub_text(t, "AgentOS's own tools"))), vec![], builtin_tools(s, t).max_w(640.0)),
        Some(c) if !s.adding_connector => connector_detail(s, c, t, l),
        _ if s.admin => (title_block(t, "Add a Connector", None), vec![], add_connector(s, t).max_w(640.0)),
        _ => (title_block(t, "Connectors", None), vec![], col().w_full().child(t.small("No connectors yet."))),
    };
    ListPage { head, filter: filter_field(t, "conn-filter", &s.conn_filter, "Filter", |s| &mut s.conn_filter), rows, note, pinned, title, actions, body: col().key("connectors").w_full().child(body) }
}

/// A built-in tool's policy, as its pop-up shows it (in the case the tab's other pop-ups use).
fn builtin_policy_name(_t: &Theme, p: ToolPolicy) -> &'static str {
    match p {
        ToolPolicy::Auto => "Don't Ask",
        _ => "Ask First",
    }
}

/// The host's own tools (opening pull requests, pushing, installing, running commands):
/// whether each asks before it runs. Installing always asks; so does a force-push, whatever
/// Push says; commands ask unless listed under Run commands (each with Ask First to undo).
fn builtin_tools(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let rows = s
        .builtins
        .iter()
        .flat_map(|b| {
            let mut rows = vec![builtin_row(s, t, b)];
            for rule in &b.allowed {
                let shown = format!("{} \u{2026}", rule.join(" "));
                let (r, key) = (rule.clone(), format!("allowed-{}", rule.join("-")));
                let names = col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(pre(t, shown.clone()))
                    .child(t.small("Runs without asking"));
                let undo = if s.admin {
                    t.button("Ask First", Btn::Default, None, move |s| s.forget_command(&r)).key(key.clone()).label(format!("Ask first before {shown}"))
                } else {
                    el()
                };
                rows.push(row().w_full().gap(10.0).pl(if mac { 28.0 } else { 30.0 }).pr(if mac { 12.0 } else { 14.0 }).py(if mac { 6.0 } else { 10.0 }).center_y().child(names).child(undo).key(format!("row-{key}")));
            }
            rows
        })
        .collect();
    let note = if s.admin {
        "AgentOS's own tools run on this computer as you, outside the sandbox, with your git and GitHub CLI logins. Shells, interpreters and build tools always ask."
    } else {
        "These run on the host itself; their policy is set on the host's own computer."
    };
    col().w_full().gap(if mac { 6.0 } else { 8.0 }).child(t.group(rows, if mac { 12.0 } else { 0.0 })).child(footnote(t, note))
        .key("builtin-tools")
}

/// One built-in tool: its title, what it does, and Ask First / Don't Ask (or Always Asks).
fn builtin_row(s: &App, t: &Theme, b: &BuiltinTool) -> El {
    let trailing = if b.can_auto {
        let key = format!("builtin-{}", b.name);
        let (k2, name, current) = (key.clone(), b.name.clone(), b.policy);
        let label = builtin_policy_name(t, b.policy);
        let mut popup = popup_button(t, key, label).label(format!("{}: {label}", b.title));
        if s.admin {
            let names = [builtin_policy_name(t, ToolPolicy::Ask), builtin_policy_name(t, ToolPolicy::Auto)];
            popup = popup.on_press_tx(move |s: &mut App, tx: &mut Tx| {
                if rune::popup_menu_supported() {
                    let menu = [ToolPolicy::Ask, ToolPolicy::Auto]
                        .into_iter()
                        .zip(names)
                        .fold(rune::PopupMenu::new(), |m, (p, n)| m.item(rune::PopupItem::new(policy_id(p), n).checked(p == current)));
                    let name = name.clone();
                    tx.popup_menu(menu, k2.clone(), move |s: &mut App, picked, _| {
                        if let Some(p) = picked.and_then(policy_of).filter(|p| *p != current) {
                            s.set_builtin_policy(&name, p);
                        }
                    });
                } else {
                    s.set_builtin_policy(&name, if current == ToolPolicy::Auto { ToolPolicy::Ask } else { ToolPolicy::Auto });
                }
            });
        } else {
            popup = popup.disabled(true).opacity(0.55);
        }
        popup
    } else {
        t.small("Always Asks").key(format!("builtin-{}", b.name))
    };
    form_row(t, &b.title, Some(b.description.clone()), trailing).key(format!("builtin-row-{}", b.name))
}

fn add_connector(s: &App, t: &Theme) -> El {
    if s.add_manual {
        return add_by_url(s, t);
    }
    let mac = t.mac();
    let input = rune::text_input(&s.conn_search, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("conn-search-field")
        .label("Search MCP servers")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Linear, Sentry, Notion…", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.conn_search)
        .on_input_change(|s: &mut App, tx: &mut Tx| {
            s.search_edited(std::time::Instant::now());
            tx.wake_after(crate::model::SEARCH_DEBOUNCE);
        })
        .on_submit(|s: &mut App, tx: &mut Tx| {
            // Return searches now.
            if !s.conn_search.text.trim().is_empty() {
                s.search_due = Some(std::time::Instant::now());
                tx.wake_after(std::time::Duration::ZERO);
            }
        });
    let mut field = row()
        .key("conn-search")
        .w_full()
        .h(if mac { 26.0 } else { 36.0 })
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
    if !s.conn_search.text.is_empty() {
        field = field.child(row().role("button").label("Clear search").help("Clear search").on_press(|s: &mut App| {
            s.conn_search.replace_text("");
            s.search_edited(std::time::Instant::now());
        }).child(icon(&ic::XMARK_CIRCLE, 13.0).color(t.text3)));
    }
    if s.conn_search.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }

    let q = s.conn_search.text.trim();
    let mut results: Vec<El> = vec![];
    let status: Option<El> = if q.is_empty() {
        Some(footnote(t, "Search the integrations.sh catalog of remote MCP servers."))
    } else if s.searching || s.search_due.is_some() || s.search_query != q {
        Some(row().key("conn-searching").gap(6.0).center_y().child(icon(&ic::SPINNER, 12.0).color(t.text2).looping(rune::LoopSpec::rotation(0.9))).child(t.small("Searching…")))
    } else if let Some(e) = &s.search_error {
        Some(text(format!("Couldn't search the catalog: {e}")).font(t.font_small()).color(t.danger).wrap_anywhere())
    } else if s.suggestions.is_empty() {
        Some(t.small(format!("No servers match \u{201c}{q}\u{201d}. Enter its URL instead.")).wrap_anywhere())
    } else {
        None
    };
    for (i, sug) in s.suggestions.iter().enumerate().filter(|_| status.is_none()) {
        results.push(suggestion_row(t, i, sug));
    }
    let manual = text("Enter a URL Instead…")
        .key("conn-manual")
        .font(TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0))
        .color(t.accent_text)
        .role("button")
        .label("Enter a URL instead")
        .focusable(true)
        .on_press(|s: &mut App| {
            s.add_manual = true;
            // Carry over what was typed when it looks like an address.
            let q = s.conn_search.text.trim().to_string();
            if q.contains('.') && !q.contains(' ') {
                s.conn_url.replace_text(&q);
            }
            s.conn_url.focused = true;
        });
    let mut c = col().key("add-connector").w_full().gap(8.0).child(field);
    if let Some(st) = status {
        c = c.child(st.pt(2.0));
    }
    if !results.is_empty() {
        c = c.child(t.group(results, if mac { 46.0 } else { 0.0 }).key("conn-results"));
    }
    c.child(footnote(t, "Servers that need an account open your browser to sign in. New connectors are on in every workspace. For two accounts on one service, add it twice and rename each (work, personal)."))
        .child(row().w_full().gap(8.0).center_y().child(manual).child(el().grow(1.0)).child(t.button("Cancel", Btn::Default, None, |s| s.close_add_connector())))
}

/// One catalog result: icon, name and domain, one line of description. Ones that need an API
/// key are shown but can't be picked yet.
fn suggestion_row(t: &Theme, i: usize, sug: &ConnectorSuggestion) -> El {
    let mac = t.mac();
    let ok = crate::model::suggestion_supported(sug);
    let size = if mac { 28.0 } else { 32.0 };
    let badge = icon_badge(sug.icon.as_deref(), size).unwrap_or_else(|| {
        let palette = ["#4b3a8c", "#0f766e", "#9a3412", "#1d4ed8", "#7e22ce"];
        let n = sug.name.bytes().map(|b| b as usize).sum::<usize>() % palette.len();
        t.badge_letter(sug.name.chars().next().unwrap_or('?').to_ascii_uppercase(), rune::color::hex(palette[n]).unwrap_or(Color::BLACK), Color::WHITE, size)
    });
    let detail = if ok { sug.description.clone().unwrap_or_else(|| sug.url.clone()) } else { "Needs an API key — not supported yet".to_string() };
    let names = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .child(row().gap(6.0).center_y().min_w(0.0).child(t.strong(sug.name.clone()).truncate().shrink()).child(t.faint(sug.domain.clone()).truncate().shrink()))
        .child(text(detail).font(t.font_small()).color(if ok { t.text2 } else { t.text3 }).truncate());
    let mut r = row()
        .key(format!("sug-{i}"))
        .w_full()
        .gap(if mac { 10.0 } else { 12.0 })
        .px(if mac { 10.0 } else { 14.0 })
        .py(if mac { 7.0 } else { 10.0 })
        .center_y()
        .role("button")
        .label(format!("Add {}", sug.name))
        .help(sug.url.clone())
        .child(badge)
        .child(names);
    if ok {
        let sg = sug.clone();
        r = r.focusable(true).hover(Color::WHITE.alpha(0.04)).on_press(move |s: &mut App| s.add_suggestion(&sg)).child(t.small_button("Add", {
            let sg = sug.clone();
            move |s| s.add_suggestion(&sg)
        }));
    } else {
        r = r.disabled(true).opacity(0.55);
    }
    r
}

/// Add by address: the URL and an optional name. How it signs in is the host's to find out.
fn add_by_url(s: &App, t: &Theme) -> El {
    let w = if t.mac() { 300.0 } else { 320.0 };
    let rows = vec![
        form_row(t, "Server URL", Some("A remote MCP server".into()), row().w(w).child(t.field_submit(&s.conn_url, "https://mcp.sentry.dev/mcp", |s| &mut s.conn_url, |s: &mut App, _: &mut Tx| s.add_connector()))),
        form_row(t, "Name", Some("Optional; agents see it in tool names".into()), row().w(w).child(t.field_submit(&s.conn_name, "e.g. work", |s| &mut s.conn_name, |s: &mut App, _: &mut Tx| s.add_connector()))),
    ];
    let back = text("Search Instead")
        .font(TextStyle::new(if t.mac() { 12.0 } else { 14.0 }, 400.0))
        .color(t.accent_text)
        .role("button")
        .label("Search the catalog instead")
        .focusable(true)
        .on_press(|s: &mut App| {
            s.add_manual = false;
            s.conn_search.focused = true;
        });
    col()
        .key("add-connector")
        .w_full()
        .gap(8.0)
        .child(t.group(rows, 12.0))
        .child(footnote(t, "If the server needs an account, your browser opens so you can sign in."))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(back)
                .child(el().grow(1.0))
                .child(t.button("Cancel", Btn::Default, None, |s| s.close_add_connector()))
                .child(t.button("Add", Btn::Primary, None, |s| s.add_connector()).key("add-connector-button").default_button()),
        )
}

/// Renaming a connector in place: Return renames, Escape cancels, the host's refusal shows
/// under it.
fn rename_field(s: &App, c: &Connector, t: &Theme) -> El {
    let mac = t.mac();
    let id = c.connector_id.clone();
    let idk = id.clone();
    let input = rune::text_input(&s.rename, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("conn-rename-field")
        .label(format!("Name of {}", c.name))
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("e.g. work", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.rename)
        .on_submit(move |s: &mut App, _: &mut Tx| s.rename_connector(&idk))
        .on_input_key(|s: &mut App, ev: &rune::KeyEvent, _: &mut Tx| {
            if ev.key == rune::Key::Escape {
                s.renaming = None;
                s.rename_error = None;
                return true;
            }
            false
        });
    let failed = s.rename_error.as_ref().is_some_and(|(cid, _)| *cid == c.connector_id);
    let mut f = row().h(if mac { 24.0 } else { 34.0 }).w(if mac { 220.0 } else { 240.0 }).px(if mac { 7.0 } else { 10.0 }).center_y().radius(t.btn_radius).fill(t.field).child(input);
    if mac {
        f = f.border(0.5, if failed { t.danger } else { t.field_border });
    }
    f = f.box_shadow(rune::Shadow { spread: 3.0, color: if failed { t.danger.alpha(0.4) } else { t.focus }, ..Default::default() });
    let idr = id.clone();
    row()
        .key("conn-renaming")
        .gap(8.0)
        .center_y()
        .child(conn_badge(t, c, if mac { 26.0 } else { 30.0 }))
        .child(f)
        .child(t.small_button("Cancel", |s| {
            s.renaming = None;
            s.rename_error = None;
        }))
        .child(t.button("Rename", Btn::Primary, None, move |s| s.rename_connector(&idr)).key("conn-rename-save").h(if mac { 22.0 } else { 34.0 }))
}

/// The chosen connector: its toolbar (name, address, what can be done to it) and its page,
/// the tools on one side and its account, defaults and workspaces on the other.
fn connector_detail(s: &App, c: &Connector, t: &Theme, l: Lay) -> (El, Vec<El>, El) {
    let mac = t.mac();
    let pad = if mac { 12.0 } else { 14.0 };
    let gap = if mac { 6.0 } else { 10.0 };
    let id = c.connector_id.clone();
    let signing = s.signing_in.get(&c.connector_id);
    let renaming = s.renaming.as_deref() == Some(c.connector_id.as_str());
    let title: El = if renaming {
        rename_field(s, c, t).key("settings-title")
    } else {
        let mut name = text(c.name.clone())
            .key("conn-name")
            .font(TextStyle::new(t.fs, MEDIUM).lh((t.fs * 1.2).round()))
            .color(t.text)
            .truncate()
            .role("button")
            .label(format!("Rename {}", c.name))
            .help(if s.admin { "Double-click to rename" } else { c.name.as_str() });
        if s.admin {
            let idr = id.clone();
            name = name.on_double_press(move |s: &mut App| s.start_rename(&idr));
        } else {
            name = name.disabled(true);
        }
        row()
            .key("settings-title")
            .gap(10.0)
            .center_y()
            .min_w(0.0)
            .child(conn_badge(t, c, if mac { 26.0 } else { 30.0 }))
            .child(col().min_w(0.0).shrink().child(name).child(t.mono_small(clip(c.url.trim_start_matches("https://"), 60)).truncate()))
    };
    let mut actions = vec![];
    if renaming {
        // The field has its own Cancel and Rename.
    } else if s.admin {
        match signing {
            Some(link) if !link.is_empty() => {
                let link = link.clone();
                actions.push(t.icon_act(&ic::GLOBE, "Open the browser again", move |s| s.open_queue.push(link.clone())));
            }
            Some(_) => {}
            None if c.status == "needs_sign_in" || (c.status == "error" && c.auth == ConnectorAuth::Oauth) => {
                let ids = id.clone();
                actions.push(t.button("Sign In…", Btn::Primary, None, move |s| s.sign_in(&ids)).key("sign-in"));
            }
            None => {}
        }
        let (idb, idf, idx, ide) = (id.clone(), id.clone(), id.clone(), id.clone());
        actions.push(t.icon_act(&ic::PENCIL, "Rename…", move |s| s.start_rename(&idb)).key("conn-rename"));
        actions.push(t.icon_act(&ic::REFRESH, "Refresh its tools", move |s| s.act("Refresh", m::CONNECTOR_REFRESH, json!({"connector_id": idf}), Refresh::Connectors)));
        actions.push(
            t.icon_act(&ic::TRASH, "Remove Connector", move |s| {
                s.act("Remove connector", m::CONNECTOR_REMOVE, json!({"connector_id": idx}), Refresh::Connectors);
                s.sel_conn = None;
            })
            .key("conn-remove"),
        );
        let enabled = c.enabled;
        actions.push(el().w(2.0));
        actions.push(
            t.switch(enabled, "On", move |s: &mut App| s.act("Turn connector on or off", m::CONNECTOR_UPDATE, json!({"connector_id": ide, "enabled": !enabled}), Refresh::Connectors))
                .key(format!("{}-enabled", c.connector_id)),
        );
    } else {
        actions.push(t.small(conn_status(s, c).0));
    }

    let mut main = col().w_full().gap(gap);
    if let Some(link) = signing.filter(|l| !l.is_empty()) {
        // Sign-in links can run to kilobytes; show the start and copy the rest.
        let link2 = link.clone();
        main = main
            .child(footnote(t, "Finish signing in in your browser. This updates by itself when you're done. If no browser opened, copy this link into one:"))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(t.mono_small(clip(link, 80)).grow(1.0).min_w(0.0))
                    .child(t.icon_action(&ic::LINK, "Copy the link", move |s, tx| {
                        tx.copy(link2.clone());
                        s.notice = Some("Copied sign-in link".into());
                    })),
            )
            .child(el().h(8.0));
    } else if c.status == "error" {
        if let Some(det) = &c.status_detail {
            main = main.child(text(det.clone()).font(t.font_small()).color(t.danger).wrap_anywhere()).child(el().h(8.0));
        }
    }
    let slug = if renaming {
        if let Some((_, why)) = s.rename_error.as_ref().filter(|(cid, _)| *cid == c.connector_id) {
            main = main.child(text(why.clone()).key("rename-error").font(t.font_small()).color(t.danger).wrap_anywhere()).child(el().h(8.0));
        }
        let new = s.rename.text.trim();
        let slug = connector_slug(if new.is_empty() { &c.name } else { new });
        format!("Sessions started after the rename see its tools as {slug}__tool. Running sessions keep {}__tool.", connector_slug(&c.name))
    } else {
        format!("Agents see its tools as {}__tool. A new name applies to sessions started afterwards.", connector_slug(&c.name))
    };

    if c.tools.is_empty() {
        let why = match c.status.as_str() {
            "needs_sign_in" => "Sign in to see what it offers.",
            "error" => "It could not be reached.",
            "ok" => "It offers none.",
            _ => "Asking it what it offers…",
        };
        main = main.child(t.group_title("Tools")).child(t.group(vec![form_row(t, "No tools yet", Some(why.into()), el())], 0.0));
    } else {
        let changed = c.tools.iter().filter(|x| x.policy_override.is_some()).count();
        let summary = if changed > 0 { format!("{} tools · {changed} changed from the default", c.tools.len()) } else { format!("{} tools", c.tools.len()) };
        main = main.child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(t.group_title("Tools"))
                .child(t.faint(summary).truncate().grow(1.0).min_w(0.0))
                .child(row().w(if mac { 180.0 } else { 200.0 }).shrink().min_w(110.0).child(filter_field(t, "tool-filter", &s.tool_filter, "Filter tools", |s| &mut s.tool_filter))),
        );
        let (kind_w, pol_w) = if l.two { (100.0, 170.0) } else { (76.0, 132.0) };
        let head_cell = |s: &str, w: Option<f32>| {
            let e = text(s.to_string()).font(TextStyle::new(if mac { 11.0 } else { 12.5 }, 400.0)).color(t.text2);
            match w {
                Some(w) => row().w(w).child(e),
                None => row().grow(1.0).min_w(0.0).child(e),
            }
        };
        // Every tool, always: nothing to open first.
        let mut table = col()
            .key(format!("tools-{}", c.connector_id))
            .w_full()
            .radius(t.box_radius)
            .fill(t.boxed)
            .clip_rounded(t.box_radius)
            .child(row().w_full().px(pad).py(if mac { 6.0 } else { 8.0 }).border_sides([0.0, 0.0, 0.5, 0.0], t.sep).child(head_cell("Tool", None)).child(head_cell("Kind", Some(kind_w))).child(head_cell("Policy", Some(pol_w))));
        if mac {
            table = table.border(0.5, t.sep);
        }
        let mut n = 0;
        for tool in c.tools.iter().filter(|x| passes(&s.tool_filter, &x.name)) {
            let key = format!("pol-{}-{}", c.connector_id, tool.name);
            let (k2, cid, name, p) = (key.clone(), c.connector_id.clone(), tool.name.clone(), tool.policy);
            let mut pol = row()
                .key(key)
                .h(if mac { 20.0 } else { 28.0 })
                .pl(8.0)
                .pr(6.0)
                .gap(6.0)
                .center_y()
                .radius(t.btn_radius)
                .fill(t.control)
                .role("combobox")
                .label(format!("{} policy: {}", tool.name, policy_short(tool.policy)))
                .child(text(policy_short(tool.policy)).font(TextStyle::new(if mac { 12.0 } else { 14.0 }, 400.0)).color(t.text))
                .child(icon(&ic::CHEVRON_DOWN, 9.0).color(t.text2));
            if s.admin {
                pol = pol.focusable(true).hover(Color::WHITE.alpha(0.06)).on_press_tx(move |s: &mut App, tx: &mut Tx| pick_policy(s, tx, k2.clone(), cid.clone(), name.clone(), p, true));
            } else {
                pol = pol.disabled(true).opacity(0.55);
            }
            let mut cell = row().w(pol_w).gap(8.0).center_y().child(pol);
            if tool.policy_override.is_some() {
                cell = cell.child(row().gap(4.0).center_y().child(t.dot(t.accent, 6.0)).child(text("changed").font(TextStyle::new(if mac { 10.5 } else { 12.0 }, 400.0)).color(t.accent_text)));
            }
            let tool_name_cell = row()
                .grow(1.0)
                .min_w(0.0)
                .pr(8.0)
                .gap(6.0)
                .center_y()
                .child(text(tool.name.clone()).font(TextStyle::new(t.fs_mono, 400.0).mono()).color(t.text).truncate().shrink())
                .children((tool.schema_tokens > 0).then(|| {
                    t.faint(format!("~{} tok", crate::home::compact_tokens(tool.schema_tokens)))
                }));
            let mut r = row()
                .key(format!("tool-{}", tool.name))
                .w_full()
                .h(if mac { 30.0 } else { 40.0 })
                .px(pad)
                .center_y()
                .help(tool.description.clone().unwrap_or_default())
                .child(tool_name_cell)
                .child(row().w(kind_w).child(t.small(if tool.kind == ToolKind::Read { "Reads" } else { "Changes" }).font(t.font())))
                .child(cell);
            if n % 2 == 1 {
                r = r.fill(Color::WHITE.alpha(0.03));
            }
            n += 1;
            table = table.child(r);
        }
        if n == 0 {
            table = table.child(row().w_full().px(pad).py(10.0).child(t.small("No tools match.")));
        }
        main = main.child(table);
    }

    // Its account, in a word.
    let (word, ink) = match c.status.as_str() {
        _ if signing.is_some() => ("Waiting for the browser…", t.warn),
        "ok" if c.auth == ConnectorAuth::None => ("No sign-in needed", t.ok),
        "ok" => ("Signed in", t.ok),
        "needs_sign_in" => ("Sign-in needed", t.warn),
        "error" => ("Error", t.danger),
        _ => ("Checking…", t.text3),
    };
    let account = row().w_full().gap(8.0).px(pad).py(if mac { 9.0 } else { 12.0 }).center_y().child(t.dot(ink, 7.0)).child(t.label(word).grow(1.0).min_w(0.0)).child(t.small(format!("{} tools", c.tools.len())));
    let default_row = |label: &str, which: &'static str, p: ToolPolicy| {
        let key = format!("pol-{}-{which}", c.connector_id);
        let (k2, cid) = (key.clone(), c.connector_id.clone());
        let picker = if s.admin {
            popup_button(t, key, policy_name(p)).on_press_tx(move |s: &mut App, tx: &mut Tx| pick_policy(s, tx, k2.clone(), cid.clone(), which.into(), p, false))
        } else {
            popup_button(t, key, policy_name(p)).disabled(true).opacity(0.55)
        };
        form_row(t, label, None, picker)
    };
    let mut side = col()
        .w_full()
        .gap(gap)
        .child(t.group_title("Account"))
        .child(t.group(vec![account], 0.0));

    // Inline Context Footprint & Harness-Aware Delivery card (protocol 31)
    if s.host_has_usage() || c.schema_tokens > 0 {
        let mode_label = |m: McpDeliveryMode| match m {
            McpDeliveryMode::Auto => "Auto (Harness)",
            McpDeliveryMode::ForceLazy => "Force Lazy",
            McpDeliveryMode::AlwaysEager => "Always Eager",
        };
        let deliv_key = format!("conn-deliv-{}", c.connector_id);
        let cur_mode = c.delivery_mode;
        let deliv_picker = if s.admin {
            let (dk, cid_d) = (deliv_key.clone(), c.connector_id.clone());
            popup_button(t, deliv_key, mode_label(cur_mode)).on_press_tx(move |s: &mut App, tx: &mut Tx| {
                if rune::popup_menu_supported() {
                    let mut menu = rune::PopupMenu::new();
                    for m in [McpDeliveryMode::Auto, McpDeliveryMode::ForceLazy, McpDeliveryMode::AlwaysEager] {
                        menu = menu.item(rune::PopupItem::new(m.as_str(), mode_label(m)).checked(m == cur_mode));
                    }
                    let cid2 = cid_d.clone();
                    tx.popup_menu(menu, dk.clone(), move |s: &mut App, picked, _| {
                        if let Some(m) = picked.and_then(McpDeliveryMode::parse) {
                            s.set_connector_delivery(&cid2, m);
                        }
                    });
                } else {
                    let next = match cur_mode {
                        McpDeliveryMode::Auto => McpDeliveryMode::ForceLazy,
                        McpDeliveryMode::ForceLazy => McpDeliveryMode::AlwaysEager,
                        McpDeliveryMode::AlwaysEager => McpDeliveryMode::Auto,
                    };
                    s.set_connector_delivery(&cid_d, next);
                }
            })
        } else {
            popup_button(t, deliv_key, mode_label(cur_mode)).disabled(true).opacity(0.55)
        };
        let size_detail = if c.schema_bytes >= 1024 {
            format!("~{} tokens ({:.1} KB JSON)", crate::home::compact_tokens(c.schema_tokens), c.schema_bytes as f64 / 1024.0)
        } else {
            format!("~{} tokens ({} B JSON)", crate::home::compact_tokens(c.schema_tokens), c.schema_bytes)
        };
        let usage_link = if s.host_has_usage() {
            let cid_u = c.connector_id.clone();
            t.small_button("View in Usage →", move |s: &mut App| {
                s.usage_expanded_mcp = Some(cid_u.clone());
                s.open_usage(crate::model::UsageSubTab::McpTools);
            })
            .key(format!("conn-view-usage-{}", c.connector_id))
        } else {
            el()
        };
        side = side
            .child(el().h(10.0))
            .child(t.group_title(if mac { "Context footprint" } else { "Context Footprint" }))
            .child(
                t.group(
                    vec![
                        form_row(t, "Raw schema size", Some(size_detail), usage_link),
                        form_row(
                            t,
                            "Delivery mode",
                            Some("Auto lets Claude use native Tool Search and defers eager harnesses per Usage policy.".into()),
                            deliv_picker,
                        ),
                    ],
                    pad,
                )
                .key(format!("conn-footprint-{}", c.connector_id)),
            );
    }

    side = side
        .child(el().h(10.0))
        .child(t.group_title(if mac { "By default" } else { "By Default" }))
        .child(t.group(vec![default_row("Tools that read", "read", c.read_policy), default_row("Tools that change things", "write", c.write_policy)], pad));
    // The same ticks as each workspace's own Connectors list, from this side.
    let mut places = vec![];
    for w in &s.workspaces {
        let on = w.connectors.contains(&c.connector_id);
        let (idw, cid) = (w.workspace_id.clone(), c.connector_id.clone());
        let current = w.connectors.clone();
        let name = ws_name(w).to_string();
        let box_el = if s.admin {
            t.checkbox(on, &name, move |s: &mut App| {
                let mut list = current.clone();
                list.retain(|x| *x != cid);
                if !on {
                    list.push(cid.clone());
                }
                s.act("Change connectors", m::WORKSPACE_UPDATE, json!({"workspace_id": idw, "connectors": list}), Refresh::Workspaces);
            })
        } else {
            t.checkbox_dimmed(on, &name)
        };
        places.push(check_row(t, box_el.key(format!("{}-in-{}", c.connector_id, w.workspace_id)), name, String::new()));
    }
    if !places.is_empty() {
        side = side.child(el().h(10.0)).child(t.group_title("Workspaces")).child(plain_group(t, places));
    }
    side = side.child(footnote(t, &slug));
    if !s.admin {
        side = side.child(local_only(t, "Connector settings"));
    }
    (title, actions, two_col(t, l, main, side))
}
