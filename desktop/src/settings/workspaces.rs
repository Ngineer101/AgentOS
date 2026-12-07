//! Workspaces settings page: folders, network access, connectors, memory, skills, project roots.

use crate::bridge::Refresh;
use crate::icons as ic;
use crate::look::Theme;
use crate::model::{login_key, App, Tab};
use crate::sheet::tilde;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextStyle, Tx};
use serde_json::json;

use super::{
    check_row, filter_field, footnote, form_row, list_empty, list_row, list_rows, local_only,
    passes, plain_group, popup_button, sub_text, title_block, trail, two_col, ws_name, Lay,
    ListPage,
};

pub(crate) fn pick_workspace_folder(tx: &mut Tx) {
    let options = rune::FileDialogOptions { title: "Add a folder agents may work in".into(), ..Default::default() };
    tx.open_folder(options, |s: &mut App, result, _| match result {
        Ok(Some(p)) => s.add_workspace_path(&p.display().to_string(), false),
        Ok(None) => {}
        Err(_) => {
            // No picker here (no portal, headless): type the path in Settings › Workspaces.
            if s.settings != Some(Tab::Workspaces) {
                s.open_settings(Tab::Workspaces);
            }
            s.adding_workspace = true;
            s.ws_path.focused = true;
        }
    });
}

pub(super) fn workspaces(s: &App, t: &Theme, l: Lay) -> ListPage {
    let mac = t.mac();
    let mut ws: Vec<&Workspace> = s.workspaces.iter().collect();
    ws.sort_by_key(|w| w.kind != WorkspaceKind::Scratch);
    let selected = s.sel_ws.clone().filter(|id| s.workspace(id).is_some()).or_else(|| ws.iter().find(|w| w.kind != WorkspaceKind::Scratch).or(ws.first()).map(|w| w.workspace_id.clone()));
    let h = if mac { 30.0 } else { 38.0 };
    let mut rows = list_rows();
    let mut any = false;
    for w in ws.iter().filter(|w| passes(&s.ws_filter, ws_name(w))) {
        any = true;
        let on = !s.ws_roots && selected.as_deref() == Some(w.workspace_id.as_str());
        let quick = w.kind == WorkspaceKind::Scratch;
        let glyph = if quick { icon(&ic::BOLT, 14.0).color(if on && mac { Color::WHITE } else { t.bolt }) } else { icon(&ic::FOLDER, 15.0).color(if on && mac { Color::WHITE } else { rune::color::hex("#5fb0ff").unwrap_or(t.accent) }) };
        let kind = match w.kind {
            WorkspaceKind::Scratch => "Built in",
            WorkspaceKind::Repo => "Git repo",
            WorkspaceKind::Folder => "Folder",
        };
        let id = w.workspace_id.clone();
        rows = rows.child(list_row(t, format!("ws-{}", w.workspace_id), on, h, row().w(16.0).center().child(glyph), ws_name(w), trail(t, on, kind, false), move |s| {
            if s.sel_ws.as_deref() != Some(id.as_str()) {
                s.host_filter.clear();
                s.host_for = None;
            }
            s.ws_roots = false;
            s.sel_ws = Some(id.clone());
            s.load_project_skills(&id);
        }));
    }
    if !any {
        rows = rows.child(list_empty(t, &s.ws_filter, "No workspaces yet."));
    }
    // Where phones may create projects was a section under the page: a row of its own now.
    let roots = match s.project_roots.len() {
        0 => "None".to_string(),
        n => format!("{n} for your iPhone"),
    };
    let pinned = list_row(
        t,
        "ws-roots".into(),
        s.ws_roots,
        h,
        row().w(16.0).center().child(icon(&ic::PHONE, 15.0).color(if s.ws_roots && mac { Color::WHITE } else { t.text2 })),
        if mac { "Project folders" } else { "Project Folders" },
        trail(t, s.ws_roots, roots, false),
        |s| s.ws_roots = true,
    );
    // The folder picker would choose a folder on this computer; the host would never see it.
    let head = if s.admin { t.icon_button(&ic::PLUS, 14.0, "Add Folder…", |_, tx| pick_workspace_folder(tx)).key("ws-add") } else { el() };
    let note = (!s.admin).then(|| footnote(t, "Folders are added on the host's own computer."));
    let (title, actions, body) = match selected.as_ref().and_then(|id| s.workspace(id)) {
        _ if s.ws_roots => project_roots(s, t),
        Some(w) => {
            let quick = w.kind == WorkspaceKind::Scratch;
            let sub = if quick { sub_text(t, "Built in") } else { t.mono_small(tilde(&w.path)).truncate() };
            let mut actions = vec![];
            if s.admin && !quick {
                let id = w.workspace_id.clone();
                actions.push(
                    t.icon_act(&ic::TRASH, "Remove Workspace", move |s| {
                        s.act("Remove workspace", m::WORKSPACE_REMOVE, json!({"workspace_id": id}), Refresh::Workspaces);
                        s.sel_ws = None;
                    })
                    .key("ws-remove"),
                );
            }
            (title_block(t, ws_name(w), Some(sub)), actions, workspace_detail(s, w, t, l))
        }
        None => (title_block(t, "Workspaces", None), vec![], col().w_full().child(t.small("No workspaces yet."))),
    };
    ListPage { head, filter: filter_field(t, "ws-filter", &s.ws_filter, "Filter", |s| &mut s.ws_filter), rows, note, pinned: Some(pinned), title, actions, body: col().key("workspaces").w_full().child(body) }
}

/// A workspace's extra hosts: by site in a box no taller than a screenful, however many
/// there are, with a filter over it. A site with several hosts is one line until opened.
fn extra_hosts(s: &App, w: &Workspace, t: &Theme) -> El {
    let mac = t.mac();
    let edit = s.admin;
    let id = w.workspace_id.clone();
    let all = &w.network.custom_hosts;
    let sites = crate::hosts::group(all);
    let q = s.host_filter.text.trim().to_lowercase();
    let pad = if mac { 10.0 } else { 12.0 };
    let (row_h, host_h) = if mac { (30.0, 26.0) } else { (38.0, 34.0) };
    let mono = || TextStyle::new(if mac { 12.0 } else { 13.0 }, 400.0).mono();
    // Sends the workspace's network with `hosts` in place of the ones it has.
    let put = |what: &'static str, hosts: Vec<String>| {
        let (id, mut net) = (id.clone(), w.network.clone());
        net.custom_hosts = hosts;
        move |s: &mut App| s.act(what, m::WORKSPACE_UPDATE, json!({"workspace_id": id, "network": net}), Refresh::Workspaces)
    };
    let remove = |gone: &[String], label: String| {
        let rest: Vec<String> = all.iter().filter(|h| !gone.contains(h)).cloned().collect();
        row().role("button").label(label.clone()).help(label).focusable(true).on_press(put("Remove host", rest)).child(icon(&ic::XMARK_CIRCLE, 12.0).color(Color::WHITE.alpha(0.3)))
    };
    let host_row = |h: &String, indent: f32| {
        let mut r = row()
            .w_full()
            .h(host_h)
            .pl(indent)
            .pr(pad)
            .gap(8.0)
            .center_y()
            .hover(Color::WHITE.alpha(0.04))
            .help(h.clone())
            // A name longer than the line ends in an ellipsis; its button stays.
            .child(text(h.clone()).font(mono()).color(if indent > 26.0 { t.text2 } else { t.text }).truncate().shrink().min_w(0.0));
        if h.starts_with("*.") {
            r = r.child(t.small("every subdomain"));
        }
        r = r.child(el().grow(1.0));
        if edit {
            r = r.child(remove(std::slice::from_ref(h), format!("Remove {h}")));
        }
        r
    };
    let mut list = col().key(format!("{id}-hosts")).w_full().max_h(row_h * 12.0).shrink().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).role("list");
    let (mut shown, mut shown_sites) = (0, 0);
    for site in &sites {
        // Typing a site's name shows all of it; anything else, the hosts that have it.
        let hosts: Vec<&String> = site.hosts.iter().filter(|h| q.is_empty() || site.name.contains(&q) || h.contains(&q)).collect();
        if hosts.is_empty() {
            continue;
        }
        shown += hosts.len();
        shown_sites += 1;
        if site.hosts.len() < 2 {
            list = list.child(host_row(hosts[0], 26.0));
            continue;
        }
        let key = format!("hosts-{id}-{}", site.name);
        let open = !q.is_empty() || s.expanded.contains(&key);
        let k2 = key.clone();
        let mut head = row()
            .key(key)
            .w_full()
            .h(row_h)
            .px(pad)
            .gap(8.0)
            .center_y()
            .role("button")
            .label(format!("{} {}'s {} hosts", if open { "Hide" } else { "Show" }, site.name, site.hosts.len()))
            .focusable(true)
            .hover(Color::WHITE.alpha(0.05))
            .hover_group()
            .on_press(move |s: &mut App| {
                if !s.expanded.remove(&k2) {
                    s.expanded.insert(k2.clone());
                }
            })
            .child(row().w(8.0).center().child(icon(if open { &ic::CHEVRON_D } else { &ic::CHEVRON_R }, 8.0).color(t.text2)))
            .child(text(site.name.clone()).font(mono()).color(t.text).truncate().shrink().min_w(0.0))
            .child(t.small(format!("{} hosts", site.hosts.len())))
            .child(el().grow(1.0));
        if edit {
            // One entry in place of the site's hosts, where that allows no one else's.
            if crate::hosts::can_merge(site) {
                let label = format!("Allow *.{} Instead", site.name);
                head = head.child(
                    row()
                        .key(format!("merge-{id}-{}", site.name))
                        .h(if mac { 20.0 } else { 26.0 })
                        .px(8.0)
                        .center_y()
                        .radius(t.btn_radius)
                        .fill(t.control)
                        .role("button")
                        .label(label.clone())
                        .help("Every subdomain of this site, in place of the ones listed")
                        .focusable(true)
                        .group_opacity(0.0, 1.0)
                        // In a narrow column a long site's offer ends in an ellipsis.
                        .shrink()
                        .min_w(0.0)
                        .on_press(put("Change network rules", crate::hosts::merged(all, site)))
                        .child(text(label).font(TextStyle::new(if mac { 11.5 } else { 13.0 }, 400.0)).color(t.text).truncate().shrink().min_w(0.0)),
                );
            }
            head = head.child(remove(&site.hosts, format!("Remove {}'s {} hosts", site.name, site.hosts.len())));
        }
        list = list.child(head);
        if open {
            for h in hosts {
                list = list.child(host_row(h, 27.0));
            }
        }
    }
    let editing = s.host_for.as_deref() == Some(w.workspace_id.as_str());
    let add_host = if !edit {
        el()
    } else if editing {
        let idh = id.clone();
        row().key(format!("{id}-host-field")).w(220.0).shrink().min_w(120.0).child(
            t.field_submit(&s.custom_host, "api.example.com", |s| &mut s.custom_host, move |s: &mut App, _: &mut Tx| {
                let h = s.custom_host.text.trim().to_string();
                if !h.is_empty() {
                    s.act("Add host", m::WORKSPACE_UPDATE, json!({"workspace_id": idh, "add_custom_host": h}), Refresh::Workspaces);
                }
                s.custom_host.clear();
                s.host_for = None;
            }),
        )
    } else {
        let idh = id.clone();
        t.small_button("Add Host…", move |s| {
            s.host_for = Some(idh.clone());
            s.custom_host = rune::TextEdit::new("");
            s.custom_host.focused = true;
        })
        .key(format!("{id}-add-host"))
    };
    let count = if q.is_empty() { crate::hosts::count_line(all.len(), sites.len()) } else { format!("{shown} of {}", all.len()) };
    let mut bar = row().w_full().gap(8.0).padding(8.0).center_y();
    bar = if all.is_empty() { bar.child(t.small("None yet.").grow(1.0)) } else { bar.child(row().grow(1.0).min_w(0.0).child(filter_field(t, &format!("{id}-host-filter"), &s.host_filter, "Filter hosts", |s| &mut s.host_filter))) };
    let mut b = col().w_full().radius(t.box_radius).fill(t.boxed).clip_rounded(t.box_radius).child(bar.child(add_host));
    if mac {
        b = b.border(0.5, t.sep);
    }
    if shown_sites > 0 {
        b = b.child(t.hairline(0.0)).child(list);
    } else if !all.is_empty() {
        b = b.child(t.hairline(0.0)).child(row().w_full().px(pad).py(10.0).child(t.small("No hosts match.")));
    }
    let mut head = row().w_full().gap(8.0).center_y().child(t.group_title(if mac { "Extra hosts" } else { "Extra Hosts" })).child(t.faint("*.example.com allows every subdomain").truncate().grow(1.0).min_w(0.0));
    if !all.is_empty() {
        head = head.child(t.small(count));
    }
    col().key(format!("{id}-extra-hosts")).w_full().gap(6.0).child(head).child(b)
}

fn workspace_detail(s: &App, w: &Workspace, t: &Theme, l: Lay) -> El {
    let mac = t.mac();
    let quick = w.kind == WorkspaceKind::Scratch;
    let id = w.workspace_id.clone();
    // A paired connection may look, not change: the host refuses updates anyway.
    let edit = s.admin;
    let preset = |p: NetworkPreset, name: &str, detail: &str| {
        let on = w.network.presets.contains(&p);
        let net = w.network.clone();
        let id = id.clone();
        let control = if edit {
            t.switch(on, name, move |s: &mut App| {
                let mut net = net.clone();
                if on {
                    net.presets.retain(|x| *x != p);
                } else {
                    net.presets.push(p);
                }
                s.act("Change network rules", m::WORKSPACE_UPDATE, json!({"workspace_id": id, "network": net}), Refresh::Workspaces);
            })
        } else {
            t.switch_dimmed(on, name)
        };
        form_row(t, name, Some(detail.to_string()), control.key(format!("{}-{:?}", w.workspace_id, p)))
    };
    let net = t.group(
        vec![
            preset(NetworkPreset::Web, "Open web", "Any public site. Your local network stays blocked."),
            preset(NetworkPreset::Packages, "Package registries", "npm, PyPI, crates.io, Go modules"),
            preset(NetworkPreset::Github, "GitHub", "github.com, its API and downloads"),
        ],
        if mac { 12.0 } else { 0.0 },
    );
    let mut conns = vec![];
    for c in &s.connectors {
        let on = w.connectors.contains(&c.connector_id);
        let (idc, cid) = (id.clone(), c.connector_id.clone());
        let current = w.connectors.clone();
        let box_el = if edit {
            t.checkbox(on, &c.name, move |s: &mut App| {
                let mut list = current.clone();
                if on {
                    list.retain(|x| *x != cid);
                } else {
                    list.push(cid.clone());
                }
                s.act("Change connectors", m::WORKSPACE_UPDATE, json!({"workspace_id": idc, "connectors": list}), Refresh::Workspaces);
            })
        } else {
            t.checkbox_dimmed(on, &c.name)
        };
        conns.push(check_row(t, box_el.key(format!("{}-{}", w.workspace_id, c.connector_id)), c.name.clone(), format!("{} tools", c.tools.len())));
    }
    let conns = if conns.is_empty() { t.group(vec![form_row(t, "No connectors", Some("Add one in the Connectors tab.".into()), el())], 0.0) } else { plain_group(t, conns) };
    let gap = if mac { 6.0 } else { 10.0 };
    let mut main = col().w_full().gap(gap);
    if s.adding_workspace {
        // No folder picker here (no portal): the path is typed.
        let add = |s: &mut App| {
            let p = s.ws_path.text.trim().to_string();
            if !p.is_empty() {
                s.add_workspace_path(&p, false);
            }
            s.ws_path.clear();
            s.adding_workspace = false;
        };
        main = main
            .child(t.group(
                vec![form_row(
                    t,
                    "Add a folder",
                    Some("A repo or plain folder agents may read and change.".into()),
                    row().w(300.0).shrink().min_w(160.0).gap(6.0).center_y().child(t.field(&s.ws_path, "/path/to/project", |s| &mut s.ws_path)).child(t.small_button("Add", add)).child(t.small_button("Cancel", |s| s.adding_workspace = false)),
                )],
                0.0,
            ))
            .child(el().h(10.0));
    }
    if quick {
        main = main.child(t.small(format!("No project folder: each session gets a fresh, empty folder of its own (in {}).", tilde(&w.path))).wrap_anywhere()).child(el().h(6.0));
    }
    main = main.child(t.group_title("Network")).child(net).child(el().h(10.0)).child(extra_hosts(s, w, t)).child(footnote(t, "The agent's own provider hosts are always allowed."));
    if !s.admin {
        main = main.child(local_only(t, "Workspace settings"));
    }
    let mut side = col()
        .w_full()
        .gap(gap)
        .child(t.group_title(if mac { "New sessions" } else { "New Sessions" }))
        .child(t.group(vec![default_login_row(s, w, t)], 0.0))
        .child(el().h(10.0))
        .child(t.group_title("Connectors"))
        .child(conns);
    for part in [workspace_skills(s, w, t), workspace_memory(s, w, t)] {
        if !part.is_empty() {
            side = side.child(el().h(10.0)).children(part);
        }
    }
    two_col(t, l, main, side)
}

/// A workspace's memory: on or off for its sessions, and whether ending sessions suggest
/// memories. Nothing for a host from before memory.
fn workspace_memory(s: &App, w: &Workspace, t: &Theme) -> Vec<El> {
    if !s.host_has_memory() {
        return vec![];
    }
    let toggle = |on: bool, field: &'static str, key: &str| {
        let id = w.workspace_id.clone();
        let sw = if s.admin {
            t.switch(on, "On", move |s: &mut App| {
                let mut p = json!({"workspace_id": id});
                p[field] = json!(!on);
                s.act("Change memory", m::WORKSPACE_UPDATE, p, Refresh::Workspaces)
            })
        } else {
            t.switch_dimmed(on, "On")
        };
        sw.key(format!("{}-{key}", w.workspace_id))
    };
    let enabled = w.memory.enabled;
    let mut consolidate = form_row(
        t,
        "Auto-consolidate memory",
        Some("Automatically synthesize timeless project knowledge after ~5 substantive sessions end. Every update can be reverted in Memory.".into()),
        toggle(w.memory.auto_consolidate, "memory_auto_consolidate", "memory-auto-consolidate"),
    );
    if !enabled {
        consolidate = consolidate.opacity(0.5);
    }
    let rows = vec![
        form_row(
            t,
            "Workspace memory",
            Some("Sessions start with this workspace's Brief and Topic Index, and agents can read and update pages.".into()),
            toggle(enabled, "memory", "memory"),
        ),
        consolidate,
    ];
    vec![
        t.group_title("Memory"),
        t.group(rows, if t.mac() { 12.0 } else { 0.0 }),
        footnote(t, "Memory pages stay on this computer and are shared by every agent here. Read, edit, or revert changes in Memory."),
    ]
}

/// A workspace's skills: its project's own, and which of the approved ones are on here.
/// Nothing for a host from before skills.
fn workspace_skills(s: &App, w: &Workspace, t: &Theme) -> Vec<El> {
    if !s.host_has_skills() {
        return vec![];
    }
    let mac = t.mac();
    let id = w.workspace_id.clone();
    let mut rows = vec![];
    if w.kind != WorkspaceKind::Scratch {
        let found = match s.project_skills.get(&w.workspace_id) {
            Some(list) if !list.is_empty() => list.iter().map(|k| k.name.clone()).collect::<Vec<_>>().join(", "),
            Some(_) => "None in .claude/skills or .agents/skills".to_string(),
            None => "The skills in its .claude/skills and .agents/skills".to_string(),
        };
        let on = w.skills.project;
        let idp = id.clone();
        let sw = if s.admin {
            t.switch(on, "On", move |s: &mut App| s.act("Change skills", m::WORKSPACE_UPDATE, json!({"workspace_id": idp, "project_skills": !on}), Refresh::Workspaces))
        } else {
            t.switch_dimmed(on, "On")
        };
        rows.push(form_row(t, "The project's own", Some(found), sw.key(format!("{}-project-skills", w.workspace_id))));
    }
    let mut checks = vec![];
    for k in s.skills.iter().filter(|k| k.state != SkillState::New) {
        let on = k.everywhere || w.skills.enabled.contains(&k.skill_id);
        let (idw, kid) = (id.clone(), k.skill_id.clone());
        let current = w.skills.enabled.clone();
        // On everywhere is changed in Skills, not one workspace at a time.
        let box_el = if s.admin && !k.everywhere {
            t.checkbox(on, &k.name, move |s: &mut App| {
                let mut list = current.clone();
                list.retain(|x| *x != kid);
                if !on {
                    list.push(kid.clone());
                }
                s.act("Change skills", m::WORKSPACE_UPDATE, json!({"workspace_id": idw, "skills": list}), Refresh::Workspaces);
            })
        } else {
            t.checkbox_dimmed(on, &k.name)
        };
        let note = match k.state {
            _ if k.everywhere => "Everywhere",
            SkillState::Changed => "Changed since approval",
            SkillState::Missing => "Uninstalled",
            _ => "",
        };
        checks.push(check_row(t, box_el.key(format!("{}-{}", w.workspace_id, k.skill_id)), k.name.clone(), note.to_string()));
    }
    if !checks.is_empty() {
        rows.push(col().w_full().py(3.0).children(checks));
    } else {
        rows.push(form_row(t, "No approved skills", Some("Approve the ones you installed in the Skills tab.".into()), el()));
    }
    vec![
        t.group_title("Skills"),
        t.group(rows, if mac { 12.0 } else { 0.0 }),
        footnote(t, "Claude Code and Codex sessions started from now get these. A project's own skills come with it: open only projects you trust."),
    ]
}

/// Where paired phones may pick or create project folders: its toolbar and its page.
fn project_roots(s: &App, t: &Theme) -> (El, Vec<El>, El) {
    let mac = t.mac();
    let mut rows = vec![];
    for r in &s.project_roots {
        let mut e = row()
            .key(format!("root-{r}"))
            .w_full()
            .gap(8.0)
            .px(12.0)
            .py(if mac { 6.0 } else { 10.0 })
            .center_y()
            .role("listitem")
            .label(r.clone())
            .child(icon(&ic::FOLDER, 15.0).color(rune::color::hex("#5fb0ff").unwrap_or(t.accent)))
            .child(t.mono(tilde(r)).color(t.text).truncate().grow(1.0).min_w(0.0));
        if s.admin {
            let gone = r.clone();
            e = e.child(t.icon_act(&ic::TRASH, "Remove This Folder", move |s| {
                let rest: Vec<String> = s.project_roots.iter().filter(|x| **x != gone).cloned().collect();
                s.set_project_roots(rest);
            }));
        }
        rows.push(e);
    }
    if rows.is_empty() {
        rows.push(form_row(t, "None", Some("Phones can't create projects.".into()), el()));
    }
    let mut actions = vec![];
    if s.admin {
        actions.push(
            t.icon_button(&ic::PLUS, 14.0, "Add Project Folder…", |_: &mut App, tx: &mut Tx| {
                let options = rune::FileDialogOptions { title: "A folder your phone may create projects in".into(), ..Default::default() };
                tx.open_folder(options, |s: &mut App, result, _| match result {
                    Ok(Some(p)) => {
                        let mut roots = s.project_roots.clone();
                        roots.push(p.display().to_string());
                        s.set_project_roots(roots);
                    }
                    Ok(None) => {}
                    Err(e) => s.error = Some(format!("Could not open the folder picker: {e}")),
                });
            })
            .key("root-add"),
        );
    }
    let mut body = col().key("project-roots").w_full().max_w(640.0).gap(if mac { 6.0 } else { 10.0 }).child(t.group(rows, 0.0));
    body = body.child(footnote(t, if s.admin { "Your iPhone can start a project in a new folder inside any of these." } else { "Project folders are chosen on the host's own computer." }));
    let title = if mac { "Project folders" } else { "Project Folders" };
    (title_block(t, title, Some(sub_text(t, "Where your iPhone may create projects"))), actions, body)
}

// ---------------------------------------------------------------------------
// A workspace's default login
// ---------------------------------------------------------------------------

const NO_DEFAULT: &str = "None — set by the next session";

fn default_login_row(s: &App, w: &Workspace, t: &Theme) -> El {
    let current = s.default_login(&w.workspace_id);
    let agents = s.info.as_ref().map(|i| i.agents.clone()).unwrap_or_default();
    let label = current.as_ref().and_then(|k| agents.iter().find(|a| &login_key(a) == k)).map(|a| a.label()).unwrap_or_else(|| NO_DEFAULT.to_string());
    let key = format!("default-login-{}", w.workspace_id);
    let (k2, ws) = (key.clone(), w.workspace_id.clone());
    let picker = if s.admin {
        popup_button(t, key, &label).on_press_tx(move |s: &mut App, tx: &mut Tx| pick_default_login(s, tx, k2.clone(), ws.clone()))
    } else {
        popup_button(t, key, &label).disabled(true).opacity(0.55)
    };
    form_row(t, "Default agent", Some("New sessions here start with this login".into()), picker)
}

/// The default-login picker: the logins that work, and None. Natively on macOS; elsewhere each
/// press steps to the next.
fn pick_default_login(s: &mut App, tx: &mut Tx, key: String, ws: String) {
    let agents: Vec<AgentStatus> = s.info.as_ref().map(|i| i.agents.iter().filter(|a| a.available).cloned().collect()).unwrap_or_default();
    let current = s.default_login(&ws);
    if rune::popup_menu_supported() {
        let mut menu = rune::PopupMenu::new();
        for a in &agents {
            let k = login_key(a);
            menu = menu.item(rune::PopupItem::new(k.clone(), a.label()).checked(current.as_deref() == Some(k.as_str())));
        }
        menu = menu.separator().item(rune::PopupItem::new("none", NO_DEFAULT).checked(current.is_none()));
        tx.popup_menu(menu, key, move |s: &mut App, picked, _| match picked {
            Some("none") => s.set_default_login(&ws, None),
            Some(k) => s.set_default_login(&ws, Some(k)),
            None => {}
        });
    } else {
        let keys: Vec<Option<String>> = agents.iter().map(|a| Some(login_key(a))).chain([None]).collect();
        let i = keys.iter().position(|k| *k == current).map(|i| (i + 1) % keys.len()).unwrap_or(0);
        s.set_default_login(&ws, keys[i].as_deref());
    }
}
