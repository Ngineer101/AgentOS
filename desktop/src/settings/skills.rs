//! Skills settings page: skill approval, status, and workspace enablement.

use crate::bridge::Refresh;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::App;
use crate::session::pre;
use crate::view::short_age;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, row, text, Color, El, TextStyle};
use serde_json::json;

use super::{
    check_row, filter_field, footnote, form_row, list_empty, list_heading, list_row, list_rows,
    local_only, passes, sub_text, title_block, trail, two_col, ws_name, Lay, ListPage,
};

/// A skill's line in the list, and whether it wants attention.
fn skill_status(s: &App, k: &Skill) -> (String, bool) {
    match k.state {
        _ if k.problem.is_some() => ("Can't be used".into(), true),
        SkillState::New => ("Not approved".into(), false),
        SkillState::Changed => ("Changed since approval".into(), true),
        SkillState::Missing => ("Uninstalled".into(), true),
        SkillState::Approved if k.everywhere => ("On everywhere".into(), false),
        SkillState::Approved => match s.workspaces.iter().filter(|w| w.skills.enabled.contains(&k.skill_id)).count() {
            0 => ("Approved, off".into(), false),
            1 => ("On in 1 workspace".into(), false),
            n => (format!("On in {n} workspaces"), false),
        },
    }
}

/// The word at the end of a skill's row, and whether it wants attention.
fn skill_trail(s: &App, k: &Skill) -> (String, bool) {
    match k.state {
        _ if k.problem.is_some() => ("Can't be used".into(), true),
        SkillState::New => (String::new(), false),
        SkillState::Changed => ("Changed".into(), true),
        SkillState::Missing => ("Uninstalled".into(), true),
        SkillState::Approved if k.everywhere => ("Everywhere".into(), false),
        SkillState::Approved => match s.workspaces.iter().filter(|w| w.skills.enabled.contains(&k.skill_id)).count() {
            0 => ("Off".into(), false),
            1 => ("1 workspace".into(), false),
            n => (format!("{n} workspaces"), false),
        },
    }
}

pub(super) fn skills(s: &App, t: &Theme, l: Lay) -> ListPage {
    let mac = t.mac();
    let selected = s.shown_skill().map(|k| k.skill_id.clone());
    let h = if mac { 28.0 } else { 36.0 };
    let shown: Vec<&Skill> = s.skills.iter().filter(|k| passes(&s.skill_filter, &k.name)).collect();
    // What wants you first, then what waits for approval, then what is in use.
    let part = |k: &Skill| if skill_trail(s, k).1 { 0 } else { 1 + (k.state != SkillState::New) as usize };
    let mut rows = list_rows();
    for (i, name) in ["Needs you", "Not approved", "Approved"].into_iter().enumerate() {
        let of: Vec<&Skill> = shown.iter().copied().filter(|k| part(k) == i).collect();
        if of.is_empty() {
            continue;
        }
        rows = rows.child(list_heading(t, format!("{name} · {}", of.len())));
        for k in of {
            let on = selected.as_deref() == Some(k.skill_id.as_str());
            let (word, warn) = skill_trail(s, k);
            let ink = if on && mac {
                Color::WHITE.alpha(0.85)
            } else if warn {
                t.warn
            } else if word == "Off" {
                t.text3
            } else {
                t.ok
            };
            // A ring until it is approved, a dot after.
            let glyph = if i == 1 { el().size(7.0, 7.0).radius(3.5).border(1.2, if on && mac { ink } else { t.text3 }) } else { el().size(7.0, 7.0).radius(3.5).fill(ink) };
            let id = k.skill_id.clone();
            rows = rows.child(list_row(t, format!("skill-row-{}", k.skill_id), on, h, glyph, &k.name, trail(t, on, word, warn), move |s| s.select_skill(&id)));
        }
    }
    if shown.is_empty() {
        rows = rows.child(list_empty(t, &s.skill_filter, "No skills installed."));
    }
    let head = t.faint(format!("{} installed", s.skills.len()));
    let (title, actions, body) = match s.shown_skill() {
        Some(k) => {
            let (st, warn) = skill_status(s, k);
            let mut actions = vec![];
            // Approving takes what is shown: only once it is here to read.
            if k.problem.is_none() && matches!(k.state, SkillState::New | SkillState::Changed) {
                let label = if k.state == SkillState::New { "Approve" } else { "Approve Change" };
                let read = s.skill_contents.as_ref().is_some_and(|c| c.skill_id == k.skill_id);
                actions.push(if s.admin && read { t.button(label, Btn::Primary, None, |s| s.approve_skill()).key("skill-approve") } else { t.button_dimmed(label, Btn::Primary, None) });
            }
            (title_block(t, &k.name, Some(sub_text(t, st).color(if warn { t.warn } else { t.text2 }))), actions, skill_detail(s, k, t, l))
        }
        None => (
            title_block(t, "Skills", None),
            vec![],
            col().w_full().max_w(640.0).gap(8.0).child(text("No Skills Installed").font(TextStyle::new(15.0, MEDIUM)).color(t.text)).child(
                t.small("Skills are folders of instructions agents load when a task calls for them. Install them in a terminal with npx skills add <repository> (they go in ~/.agents/skills), then approve them here.")
                    .wrap_anywhere(),
            ),
        ),
    };
    ListPage { head, filter: filter_field(t, "skill-filter", &s.skill_filter, "Filter", |s| &mut s.skill_filter), rows, note: None, pinned: None, title, actions, body: col().key("skills").w_full().child(body) }
}

/// A label and what it names, in a box of them (Folder, From, Files).
fn kv(t: &Theme, label: &str, value: El) -> El {
    let mac = t.mac();
    row().w_full().gap(10.0).px(if mac { 12.0 } else { 14.0 }).py(if mac { 8.0 } else { 12.0 }).items_start().child(row().w(if mac { 52.0 } else { 60.0 }).child(text(label.to_string()).font(t.font()).color(t.text2))).child(value.grow(1.0).min_w(0.0))
}

/// The chosen skill: what agents would read on one side; its approval, where it came from
/// and where it is on, on the other.
fn skill_detail(s: &App, k: &Skill, t: &Theme, l: Lay) -> El {
    let mac = t.mac();
    let pad = if mac { 12.0 } else { 14.0 };
    let gap = if mac { 6.0 } else { 10.0 };
    let id = k.skill_id.clone();
    let contents = s.skill_contents.as_ref().filter(|c| c.skill_id == k.skill_id);
    let approved = k.state != SkillState::New;

    let mut main = col().w_full().gap(gap);
    if !k.description.is_empty() {
        main = main.child(text(k.description.clone()).font(TextStyle::new(t.fs, 400.0).lh((t.fs * 1.45).round())).color(t.text).wrap_anywhere().selectable(true)).child(el().h(8.0));
    }
    if let Some(c) = contents {
        const SHOWN_TEXT: usize = 12_000;
        let mut body: String = c.text.chars().take(SHOWN_TEXT).collect();
        if body.len() < c.text.len() {
            body.push_str("\n…");
        }
        let mut page = col().w_full().px(if mac { 16.0 } else { 18.0 }).py(14.0).radius(t.box_radius).fill(Color::BLACK.alpha(0.22)).clip_rounded(t.box_radius).child(pre(t, body));
        if mac {
            page = page.border(0.5, t.sep);
        }
        main = main
            .child(row().w_full().gap(8.0).center_y().child(t.group_title(if approved { "SKILL.md · as it is installed now" } else { "SKILL.md · what agents would get" })).child(el().grow(1.0)).child(t.faint(format!("{} lines", c.text.lines().count()))))
            .child(page);
    } else if let Some((_, err)) = s.skill_contents_error.as_ref().filter(|(eid, _)| eid == &k.skill_id) {
        main = main
            .child(t.small(format!("Could not read the skill: {err}")).color(t.danger).wrap_anywhere())
            .child(row().child(t.button("Try Again", Btn::Default, None, |s| s.load_skill_contents())));
    } else if k.state != SkillState::Missing && k.problem.is_none() && s.admin {
        main = main.child(t.faint("Reading the skill…"));
    }

    let status = match (&k.problem, k.state) {
        (Some(p), _) => form_row(t, "Can't be used", Some(p.clone()), el()),
        (None, SkillState::New) => form_row(t, "Not approved", Some("No session is given it, or can read it where it is installed.".into()), el()),
        (None, SkillState::Approved) => form_row(t, "Approved", k.approved_at.map(|at| format!("{} ago. Sessions get the copy taken then.", short_age(at, t.look))), el()),
        (None, SkillState::Changed) => form_row(t, "Changed since you approved it", Some("Claude Code sessions keep the copy you approved, and Codex sessions get none, until you approve what it is now.".into()), el()),
        (None, SkillState::Missing) => form_row(t, "No longer installed", Some("Sessions keep the copy you approved.".into()), el()),
    };
    let mut side = col().w_full().gap(gap).child(t.group_title("Status")).child(t.group(vec![status], 0.0));

    let warnings = contents.map(|c| &c.warnings).unwrap_or(&k.warnings);
    if !warnings.is_empty() {
        let lines = warnings.iter().map(|w| row().w_full().px(pad).py(if mac { 7.0 } else { 10.0 }).child(t.small(w.clone()).color(t.warn).wrap_anywhere().grow(1.0).min_w(0.0))).collect();
        side = side.child(el().h(10.0)).child(t.group_title(if mac { "Worth knowing" } else { "Worth Knowing" })).child(t.group(lines, pad));
    }

    let mut installed = vec![kv(t, "Folder", t.mono(k.path.clone()).color(t.text).wrap_anywhere())];
    if let Some(src) = &k.source {
        installed.push(kv(t, "From", t.label(src.clone()).wrap_anywhere()));
    }
    if let Some(c) = contents {
        const SHOWN_FILES: usize = 12;
        let mut files = col().w_full().gap(3.0);
        for f in c.files.iter().take(SHOWN_FILES) {
            files = files.child(row().w_full().gap(8.0).center_y().child(t.mono_small(f.path.clone()).color(t.text).truncate().grow(1.0).min_w(0.0)).child(if f.script { t.small("Script").color(t.warn) } else { el() }).child(t.faint(crate::view::human_size(f.bytes))));
        }
        if c.files.len() > SHOWN_FILES {
            files = files.child(t.faint(format!("and {} more", c.files.len() - SHOWN_FILES)));
        }
        installed.push(kv(t, "Files", files));
    }
    side = side.child(el().h(10.0)).child(t.group_title("Installed")).child(t.group(installed, pad));

    // Where it is on: every workspace, or the ones ticked. Nowhere until it is approved.
    let live = approved && s.admin;
    let (everywhere, ide) = (k.everywhere, id.clone());
    let sw = if live {
        t.switch(everywhere, "On", move |s: &mut App| s.act("Change skill", m::SKILL_UPDATE, json!({"skill_id": ide, "everywhere": !everywhere}), Refresh::Skills))
    } else {
        t.switch_dimmed(approved && everywhere, "On")
    };
    let mut places = vec![];
    for w in &s.workspaces {
        let on = approved && (k.everywhere || w.skills.enabled.contains(&k.skill_id));
        let (idw, kid) = (w.workspace_id.clone(), k.skill_id.clone());
        let current = w.skills.enabled.clone();
        let name = ws_name(w).to_string();
        let box_el = if live && !k.everywhere {
            t.checkbox(on, &name, move |s: &mut App| {
                let mut list = current.clone();
                list.retain(|x| *x != kid);
                if !on {
                    list.push(kid.clone());
                }
                s.act("Change skills", m::WORKSPACE_UPDATE, json!({"workspace_id": idw, "skills": list}), Refresh::Skills);
            })
        } else {
            t.checkbox_dimmed(on, &name)
        };
        places.push(check_row(t, if approved { box_el.key(format!("{}-in-{}", k.skill_id, w.workspace_id)) } else { box_el }, name, String::new()));
    }
    let every = form_row(t, "In every workspace", Some("Always on everywhere; turn off to choose per workspace.".into()), if approved { sw.key(format!("{}-everywhere", k.skill_id)) } else { sw });
    let mut on_in = vec![every];
    if !places.is_empty() {
        on_in.push(col().w_full().py(3.0).children(places));
    }
    let mut on_in = col().w_full().gap(gap).child(t.group_title(if mac { "Where it is on" } else { "Where It Is On" })).child(t.group(on_in, pad));
    if !approved {
        on_in = on_in.opacity(0.45);
    }
    side = side.child(el().h(10.0)).child(on_in);

    side = side.child(footnote(t, "Approving keeps a copy of exactly these files; links inside a skill are never followed. Anything a skill has the agent run, runs in the session's sandbox like the rest of its work."));
    if approved && s.admin {
        let idr = id.clone();
        side = side.child(
            row().w_full().pt(4.0).child(
                t.button("Revoke Approval", Btn::Destructive, None, move |s| {
                    s.act("Revoke skill", m::SKILL_REVOKE, json!({"skill_id": idr}), Refresh::Skills);
                })
                .key("skill-revoke"),
            ),
        );
    }
    if !s.admin {
        side = side.child(local_only(t, "Skills"));
    }
    side = side.child(el().h(4.0)).child(footnote(
        t,
        "Skills in ~/.agents/skills (where npx skills add puts them), ~/.claude/skills and ~/.codex/skills are listed. None reaches a session until you approve it, and then as the copy taken when you did. Approved skills are on by default for all workspaces (including new ones); Claude Code and Codex sessions get them, along with each project's own.",
    ));
    col().key(format!("skill-{}", k.skill_id)).w_full().child(two_col(t, l, main, side))
}
