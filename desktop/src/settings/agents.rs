//! Agents settings page: installed agents, profiles, sign-in, and model gateways.

use crate::bridge::Refresh;
use crate::icons as ic;
use crate::look::{agent_badge, Btn, Theme, MEDIUM};
use crate::model::{login_key, App};
use crate::sheet::tilde;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, TextStyle, Tx};
use serde_json::json;

use super::general::voice_box;
use super::{footnote, form_row, local_only, section};

fn login_detail(a: &AgentStatus) -> String {
    let mut parts = vec![if a.profile_name.is_some() { "Profile".to_string() } else { "Default login".to_string() }];
    if let Some(d) = &a.config_dir {
        parts.push(tilde(d));
    }
    if a.profile_name.is_none() {
        if let Some(v) = &a.version {
            parts.push(v.clone());
        }
    }
    parts.join(" · ")
}

fn sessions_of(s: &App, key: &str) -> (usize, usize) {
    let mine: Vec<&Session> = s.sessions.iter().filter(|x| x.profile_id.clone().unwrap_or_else(|| x.agent.as_str().to_string()) == key).collect();
    (mine.iter().filter(|x| !x.state.is_terminal()).count(), mine.len())
}

pub(super) fn agents(s: &App, t: &Theme) -> El {
    let Some(info) = &s.info else { return col().w_full().child(t.small("Waiting for the host…")) };
    if !t.mac() {
        return gnome_agents(s, info, t);
    }
    let selected = s.sel_agent.clone().or_else(|| info.agents.iter().find(|a| a.profile_id.is_some() && a.profile_name.is_some()).map(login_key));
    let mut rows = vec![];
    for a in &info.agents {
        let key = login_key(a);
        let on = selected.as_deref() == Some(key.as_str());
        let status = if a.available {
            t.status(t.ok, "Ready", false)
        } else {
            t.status(t.warn, &a.problem.clone().map(|p| capitalize(&p)).unwrap_or_else(|| "Unavailable".into()), true)
        };
        let k2 = key.clone();
        let mut r = row()
            .key(format!("agent-{key}"))
            .w_full()
            .gap(10.0)
            .px(12.0)
            .py(10.0)
            .center_y()
            .role("listitem")
            .label(a.label())
            .focusable(true)
            .on_press(move |s: &mut App| s.sel_agent = Some(k2.clone()))
            .child(agent_badge(t, a.agent, 26.0, true))
            .child(col().grow(1.0).min_w(0.0).child(t.label(a.label())).child(t.small(login_detail(a))))
            .child(status);
        if on {
            r = r.fill(t.accent.alpha(0.22));
        }
        rows.push(r);
    }
    let sel = info.agents.iter().find(|a| Some(login_key(a)) == selected);
    let removable = sel.and_then(|a| a.profile_name.as_ref().and(a.profile_id.clone()));
    let remove: Option<Box<dyn Fn(&mut App)>> = if s.admin {
        removable.map(|id| {
            Box::new(move |s: &mut App| {
                s.act("Remove profile", m::AGENT_PROFILE_REMOVE, json!({"profile_id": id}), Refresh::HostInfo);
                s.sel_agent = None;
            }) as Box<dyn Fn(&mut App)>
        })
    } else {
        None
    };
    let list = if s.admin {
        t.group(rows, 48.0).child(t.plus_minus(
            "Add a Login",
            |s: &mut App, _: &mut Tx| {
                s.adding_profile = true;
                s.profile_name.focused = true;
            },
            remove,
            "+ adds another login (a profile) of an agent",
        ))
    } else {
        t.group(rows, 48.0)
    };
    let mut c = col().key("agents").w_full().gap(18.0).child(section(t, "Agent logins", Some("Each login can be picked per session".into()), list));
    if !s.admin {
        c = c.child(local_only(t, "Logins"));
    }
    if let Some(p) = sign_in_panel(s, info, t) {
        c = c.child(p);
    }
    if s.adding_profile {
        c = c.child(profile_form(s, info, t));
    } else if let Some(a) = sel {
        c = c.child(agent_detail(s, a, t));
    }
    if let Some(g) = model_gateways(s, t) {
        c = c.child(g);
    }
    c
}

/// Model gateways: one row per kind the host knows, with its key set,
/// replaced or removed here (admin only). `None` for a host without them.
fn model_gateways(s: &App, t: &Theme) -> Option<El> {
    if !s.host_has_model_gateways() {
        return None;
    }
    let field_w = if t.mac() { 260.0 } else { 300.0 };
    let mut rows = vec![];
    for kind in ModelGatewayKind::ALL {
        let set = s.model_gateways.iter().find(|g| g.kind == kind);
        let agents = kind.agents().iter().map(|a| a.display_name()).collect::<Vec<_>>().join(", ");
        let detail = match set {
            Some(g) => format!("Key {} · models for {agents}", g.key_hint),
            None => format!("Not set up · would serve {agents}"),
        };
        let editing = s.gateway_editing == Some(kind);
        let trailing = if !s.admin {
            el()
        } else if editing {
            row()
                .w(field_w)
                .gap(6.0)
                .center_y()
                .child(row().grow(1.0).min_w(0.0).child(t.field_submit(&s.gateway_key, "API key", |s| &mut s.gateway_key, |s: &mut App, _: &mut Tx| s.save_gateway_key()).key(format!("gateway-key-{}", kind.as_str()))))
                .child(t.small_button("Save", |s| s.save_gateway_key()).key(format!("gateway-save-{}", kind.as_str())))
                .child(t.small_button("Cancel", |s| s.edit_gateway_key(None)))
        } else {
            let page = kind.key_page();
            let mut r = row().gap(8.0).center_y();
            if set.is_none() {
                r = r.child(t.icon_action(&ic::EXTERNAL, "Get a key: open the gateway's page", move |s, tx| {
                    if tx.open_url(page).is_err() {
                        s.error = Some(format!("Could not open the browser. The key page is {page}"));
                    }
                }));
            }
            r = r.child(
                t.icon_act(&ic::KEY, if set.is_some() { "Replace Key" } else { "Add Key" }, move |s| s.edit_gateway_key(Some(kind)))
                    .key(format!("gateway-edit-{}", kind.as_str())),
            );
            if set.is_some() {
                r = r.child(
                    t.icon_act_danger(&ic::TRASH, "Remove the key", move |s| s.act("Remove the gateway", m::MODEL_GATEWAY_REMOVE, json!({"kind": kind}), Refresh::ModelGateways))
                        .key(format!("gateway-remove-{}", kind.as_str())),
                );
            }
            r
        };
        rows.push(form_row(t, kind.display_name(), Some(detail), trailing).key(format!("gateway-{}", kind.as_str())));
    }
    let note = "The key stays on the host's computer. Sessions reach the gateway through the host, which adds the key on the way out, so agents never see it. Pick a gateway model from a session's model menu.";
    let mut c = col()
        .key("model-gateways")
        .w_full()
        .gap(6.0)
        .child(section(t, "Model Gateways", Some("Open models through one key".into()), t.group(rows, if t.mac() { 12.0 } else { 0.0 })))
        .child(footnote(t, note));
    if !s.admin {
        c = c.child(local_only(t, "Gateways"));
    }
    Some(c)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn agent_detail(s: &App, a: &AgentStatus, t: &Theme) -> El {
    let key = login_key(a);
    let (live, total) = sessions_of(s, &key);
    let env = a.agent.profile_env().unwrap_or("its config folder setting");
    let mut rows = vec![];
    if let Some(n) = &a.profile_name {
        rows.push(form_row(t, "Name", None, t.label(n.clone())));
    }
    if let Some(d) = &a.config_dir {
        let dir = d.clone();
        // Over a paired connection the folder is on another computer; opening
        // it here would show the wrong thing, or nothing.
        let trailing = if s.admin {
            let btn = t.icon_act(&ic::FOLDER, if t.mac() { "Show in Finder" } else { "Open Folder" }, move |s| s.reveal(&dir));
            row().gap(10.0).center_y().child(t.mono(tilde(d)).color(t.text2)).child(btn)
        } else {
            row().child(t.mono(tilde(d)).color(t.text2))
        };
        rows.push(form_row(t, "Config folder", Some(format!("What {env} points at")), trailing));
    }
    let login_state = if a.available { "Logged in".to_string() } else { capitalize(a.problem.as_deref().unwrap_or("not logged in")) };
    let fix = a.fix.clone();
    let login_btn = match fix {
        Some(f) if !a.available => t.icon_action(&ic::COPY, "Copy Login Command", move |s, tx| {
            tx.copy(f.clone());
            s.notice = Some(format!("Copied. Run it in a terminal: {f}"));
        }),
        _ => el(),
    };
    let login_btn = match sign_in_button(s, a, t) {
        Some(b) => row().gap(8.0).center_y().child(login_btn).child(b),
        None => login_btn,
    };
    rows.push(form_row(t, "Login", Some(login_state), login_btn));
    rows.push(form_row(t, "Sessions", None, t.small(format!("{live} live · {total} total")).font(TextStyle::new(t.fs, 400.0))));
    let note = if a.profile_name.is_some() {
        "Sessions on this login can write only to its folder, and no other session can read it. Removing the profile keeps the folder."
    } else {
        "The agent's own login. Add a profile with + to use a second subscription (work and personal, say)."
    };
    col().w_full().gap(6.0).child(t.section_title(&a.label())).child(t.group(rows, 12.0)).child(footnote(t, note))
}

/// "Sign In" for a login the host can sign in from the app. Shown for a
/// login that reads as logged in too ("Sign In Again"): one that ran out
/// still does, until a session finds out.
fn sign_in_button(s: &App, a: &AgentStatus, t: &Theme) -> Option<El> {
    if !a.sign_in {
        return None;
    }
    let (agent, id) = (a.agent, login_key(a));
    let busy = s.agent_login.as_ref().is_some_and(|l| l.agent == agent && l.profile_id == id);
    let title = if a.logged_in { "Sign In Again" } else { "Sign In" };
    let b = t.small_button(title, move |s| s.start_agent_login(agent, id.clone())).key(format!("sign-in-{}", login_key(a)));
    Some(if busy { b.disabled(true).opacity(0.55) } else { b })
}

/// The sign-in that is waiting: where to finish it, and a place for the
/// code its page may end with.
fn sign_in_panel(s: &App, info: &HostInfo, t: &Theme) -> Option<El> {
    let l = s.agent_login.as_ref()?;
    let name = info
        .agents
        .iter()
        .find(|a| a.agent == l.agent && login_key(a) == l.profile_id)
        .map(|a| a.label())
        .unwrap_or_else(|| l.agent.display_name().to_string());
    let checking = l.state == AgentLoginState::Checking;
    // At the computer the host's login command opened the page itself; over
    // a paired connection it could not, so the link is the way in.
    let key = l.answer == AgentLoginAnswer::ApiKey;
    let how = if key {
        "Open the dashboard, create an API key, and paste it here."
    } else if s.admin {
        "The sign-in page opened in this computer's browser. Sign in there. If the page ends with a code instead of finishing by itself, paste the code here."
    } else {
        "Open the sign-in page, sign in, then paste the code the page ends with."
    };
    let (page_label, open_help, copy_help) = if key {
        ("Dashboard", "Open the dashboard", "Copy the dashboard link")
    } else {
        ("Sign-in page", "Open the sign-in page", "Copy the sign-in link")
    };
    let mut links = row().gap(8.0).center_y();
    if let Some(url) = l.url.clone() {
        let u = url.clone();
        links = links
            .child(t.icon_action(&ic::EXTERNAL, open_help, move |s, tx| {
                if tx.open_url(&u).is_err() {
                    s.error = Some("Could not open the browser. Copy the link instead.".into());
                }
            }))
            .child(t.icon_action(&ic::LINK, copy_help, move |s, tx| {
                tx.copy(url.clone());
                s.notice = Some("Copied the link.".into());
            }));
    }
    let mut rows = vec![form_row(t, page_label, Some(how.into()), links)];
    if l.wants_code {
        let field_w = if t.mac() { 300.0 } else { 340.0 };
        let trailing = if checking {
            row().child(t.small(if key { "Saving the key…" } else { "Checking the code…" }))
        } else {
            row()
                .w(field_w)
                .gap(6.0)
                .center_y()
                .child(row().grow(1.0).min_w(0.0).child(t.field_submit(&s.login_code, if key { "API key" } else { "Code from the page" }, |s| &mut s.login_code, |s: &mut App, _: &mut Tx| s.send_login_code()).key("login-code")))
                .child(t.small_button("Submit", |s| s.send_login_code()).key("login-code-submit"))
        };
        rows.push(form_row(t, if key { "API key" } else { "Code" }, None, trailing));
    }
    Some(
        col()
            .key("sign-in-panel")
            .w_full()
            .gap(6.0)
            .child(t.section_title(format!("Signing in to {name}")))
            .child(t.group(rows, 12.0))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .pt(6.0)
                    .child(footnote(t, if key { "The host runs the agent's own login command and waits up to ten minutes. The key is handed to it, kept where the agent keeps its login, and never logged." } else { "The host runs the agent's own login command and waits up to ten minutes. The code is handed to it and not kept." }).shrink())
                    .child(el().grow(1.0))
                    .child(t.button("Cancel", Btn::Default, None, |s| s.cancel_agent_login()).key("sign-in-cancel")),
            ),
    )
}

/// "Add a login": another login of an agent, kept in its own config folder.
fn profile_form(s: &App, info: &HostInfo, t: &Theme) -> El {
    let mut kinds: Vec<AgentKind> = vec![];
    for a in &info.agents {
        if a.agent.profile_env().is_some() && !kinds.contains(&a.agent) {
            kinds.push(a.agent);
        }
    }
    let mut pick = row().gap(6.0).flex_wrap();
    for kind in kinds {
        let on = s.profile_agent == Some(kind);
        pick = pick.child(t.button(kind.display_name(), if on { Btn::Primary } else { Btn::Default }, None, move |s| s.profile_agent = Some(kind)).key(format!("kind-{}", kind.as_str())));
    }
    let setting = s
        .profile_agent
        .and_then(|a| a.profile_env())
        .map(|v| format!("The folder the agent's {v} setting points at, e.g. ~/.claude-work. Log in there once (the command shows after adding)."))
        .unwrap_or_else(|| "Pick the agent, then give the login a name and its config folder.".into());
    let choose = t.small_button_tx("Choose…", |_, tx| {
        let options = rune::FileDialogOptions { title: "The agent's config folder".into(), ..Default::default() };
        tx.open_folder(options, |s: &mut App, result, _| match result {
            Ok(Some(p)) => s.profile_dir.replace_text(&p.display().to_string()),
            Ok(None) => {}
            Err(e) => s.error = Some(format!("Could not open the folder picker: {e}")),
        });
    });
    let field_w = if t.mac() { 300.0 } else { 340.0 };
    let rows = vec![
        form_row(t, "Agent", None, pick),
        form_row(t, "Name", None, row().w(field_w).child(t.field(&s.profile_name, "Work", |s| &mut s.profile_name))),
        form_row(t, "Config folder", Some(setting), row().w(field_w).gap(6.0).center_y().child(row().grow(1.0).min_w(0.0).child(t.field_submit(&s.profile_dir, "~/.claude-work", |s| &mut s.profile_dir, |s: &mut App, _: &mut Tx| s.add_profile()))).child(choose)),
    ];
    col()
        .key("profile-form")
        .w_full()
        .gap(6.0)
        .child(t.section_title("New login"))
        .child(t.group(rows, 12.0))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .pt(6.0)
                .child(footnote(t, "Each login is its own subscription. New sessions can pick it; its folder stays hidden from every other session.").shrink())
                .child(el().grow(1.0))
                .child(t.button("Cancel", Btn::Default, None, |s| s.adding_profile = false))
                .child(t.button("Add Login", Btn::Primary, None, |s| s.add_profile()).key("add-profile")),
        )
}

fn gnome_agents(s: &App, info: &HostInfo, t: &Theme) -> El {
    let mut rows = vec![];
    for a in &info.agents {
        let key = login_key(a);
        let profile = a.profile_name.is_some();
        let open = profile && s.sel_agent.as_deref() == Some(key.as_str());
        let k2 = key.clone();
        let mut r = row()
            .key(format!("agent-{key}"))
            .w_full()
            .gap(12.0)
            .px(14.0)
            .py(12.0)
            .center_y()
            .child(agent_badge(t, a.agent, 32.0, true))
            .child(col().grow(1.0).min_w(0.0).child(t.label(a.label())).child(t.small(if a.available { login_detail(a) } else { capitalize(a.problem.as_deref().unwrap_or("not logged in")) })));
        if a.available {
            r = r.child(text("Ready").font(TextStyle::new(13.0, 400.0)).color(t.ok));
            if let Some(b) = sign_in_button(s, a, t) {
                r = r.child(b);
            }
        } else if let Some(b) = sign_in_button(s, a, t) {
            r = r.child(b);
        } else if let Some(f) = a.fix.clone() {
            r = r.child(t.button_tx("How to Log In", Btn::Default, None, move |s, tx| {
                tx.copy(f.clone());
                s.notice = Some(format!("Copied. Run it in a terminal: {f}"));
            }));
        }
        if profile {
            r = r
                .role("button")
                .expanded(open)
                .focusable(true)
                .on_press(move |s: &mut App| s.sel_agent = if s.sel_agent.as_deref() == Some(k2.as_str()) { None } else { Some(k2.clone()) })
                .child(icon(if open { &ic::CHEVRON_UP } else { &ic::CHEVRON_DOWN }, 14.0).color(t.text));
        }
        let mut block = col().w_full().child(r);
        if open {
            let (live, _) = sessions_of(s, &key);
            let env = a.agent.profile_env().unwrap_or("");
            let sub = |title: &str, detail: El, trailing: El| {
                row()
                    .w_full()
                    .pl(58.0)
                    .pr(14.0)
                    .py(10.0)
                    .gap(10.0)
                    .center_y()
                    .border_sides([1.0, 0.0, 0.0, 0.0], Color::BLACK.alpha(0.25))
                    .child(col().grow(1.0).min_w(0.0).gap(2.0).child(t.label(title.to_string())).child(detail))
                    .child(trailing)
            };
            if let Some(n) = &a.profile_name {
                block = block.child(
                    row()
                        .w_full()
                        .pl(58.0)
                        .pr(14.0)
                        .py(10.0)
                        .border_sides([1.0, 0.0, 0.0, 0.0], Color::BLACK.alpha(0.25))
                        .child(col().gap(2.0).child(t.small("Name")).child(t.label(n.clone()))),
                );
            }
            if let Some(d) = &a.config_dir {
                let trailing = if s.admin {
                    let dir = d.clone();
                    row().size(34.0, 34.0).center().radius(t.btn_radius).role("button").label("Open the folder").hover(Color::WHITE.alpha(0.08)).on_press(move |s: &mut App| s.reveal(&dir)).child(icon(&ic::FOLDER, 16.0).color(t.text))
                } else {
                    el()
                };
                block = block.child(sub(
                    "Config Folder",
                    t.mono_small(format!("{} · {env}", tilde(d))),
                    trailing,
                ));
            }
            let login = if a.available { format!("Logged in · {live} live session{}", if live == 1 { "" } else { "s" }) } else { capitalize(a.problem.as_deref().unwrap_or("")) };
            let copy = match a.fix.clone() {
                Some(f) => t.icon_action(&ic::COPY, "Copy Login Command", move |s, tx| {
                    tx.copy(f.clone());
                    s.notice = Some(format!("Copied: {f}"));
                }),
                None => el(),
            };
            block = block.child(sub("Login", t.small(login), copy));
            if let Some(id) = a.profile_id.clone().filter(|_| s.admin) {
                block = block.child(
                    row().w_full().pl(58.0).py(10.0).border_sides([1.0, 0.0, 0.0, 0.0], Color::BLACK.alpha(0.25)).child(t.icon_act_danger(&ic::TRASH, "Remove Profile…", move |s| {
                        s.act("Remove profile", m::AGENT_PROFILE_REMOVE, json!({"profile_id": id}), Refresh::HostInfo);
                        s.sel_agent = None;
                    })),
                );
            }
            block = block.fill(Color::WHITE.alpha(0.02));
        }
        rows.push(block);
    }
    let add = row()
        .h(34.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(t.btn_radius)
        .fill(t.control)
        .role("button")
        .label("Add Profile")
        .hover(Color::WHITE.alpha(0.06))
        .child(icon(&ic::PLUS, 13.0).color(t.text))
        .child(text("Add Profile").font(TextStyle::new(14.5, MEDIUM)).color(t.text));    let add = if s.admin {
        add.on_press(|s: &mut App| s.adding_profile = true)
    } else {
        add.disabled(true).opacity(0.55)
    };
    let head = row()
        .w_full()
        .center_y()
        .child(col().grow(1.0).gap(2.0).child(t.section_title("Agent Logins")).child(t.small("Each login can be picked when you start a session").font(TextStyle::new(14.0, 400.0))))
        .child(add);
    let mut c = col().key("agents").w_full().gap(24.0).child(col().w_full().gap(12.0).child(head).child(t.group(rows, 0.0)));
    if let Some(p) = sign_in_panel(s, info, t) {
        c = c.child(p);
    }
    if !s.admin {
        c = c.child(local_only(t, "Logins"));
    }
    if s.adding_profile {
        c = c.child(profile_form(s, info, t));
    }
    if let Some(g) = model_gateways(s, t) {
        c = c.child(g);
    }
    c.child(col().w_full().gap(12.0).child(t.section_title("Voice Input")).child(voice_box(s, t)))
}
