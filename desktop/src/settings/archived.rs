//! Archived sessions settings page.

use crate::icons as ic;
use crate::look::Theme;
use crate::model::App;
use crate::view::short_age;
use agenthost_proto::*;
use rune::{col, el, row, El};

use super::{footnote, form_row};

pub(super) fn archived(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let q = s.archive_search.text.trim().to_lowercase();
    let mut rows = vec![];
    for x in &s.archived {
        let title = x.title.clone().unwrap_or_else(|| s.login_label(x));
        let ws = s.workspace(&x.workspace_id).map(|w| if w.kind == WorkspaceKind::Scratch { "Quick tasks".to_string() } else { w.name.clone() }).unwrap_or_default();
        let login = s.login_label(x);
        if !q.is_empty() && ![&title, &ws, &login].iter().any(|f| f.to_lowercase().contains(&q)) {
            continue;
        }
        let when = x.archived_at.map(|ts| {
            let a = short_age(ts, s.look);
            if a == "now" { "Archived just now".to_string() } else { format!("Archived {a} ago") }
        });
        let (open, unarchive, resume, fork) = (x.session_id.clone(), x.session_id.clone(), x.session_id.clone(), x.session_id.clone());
        let resumable = s.can_resume(x);
        let forkable = s.can_fork(x);
        rows.push(
            row()
                .key(format!("archived-{}", x.session_id))
                .w_full()
                .gap(10.0)
                .px(12.0)
                .py(if mac { 8.0 } else { 12.0 })
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(t.label(title).truncate())
                        .child(t.small(format!("{login} · {ws}{}", when.map(|w| format!(" · {w}")).unwrap_or_default())).truncate()),
                )
                .child(t.icon_act(&ic::EYE, "Open it to read", move |s| {
                    s.close_overlays();
                    s.open_session(&open);
                }))
                .children(forkable.then(|| t.icon_act(&ic::BRANCH, "Fork", move |s| s.request_fork(&fork, None)).key(format!("fork-{}", x.session_id)).help("Start a new session from this conversation")))
                .children(resumable.then(|| t.icon_act(&ic::PLAY, "Resume", move |s| s.resume_session(&resume)).key(format!("resume-{}", x.session_id)).help("Unarchive it and carry on where it stopped")))
                .child(t.icon_act(&ic::REOPEN, "Unarchive", move |s| s.unarchive(&unarchive)).key(format!("unarchive-{}", x.session_id))),
        );
    }
    if rows.is_empty() {
        let msg = if q.is_empty() { "No archived sessions" } else { "No archived sessions match" };
        rows.push(form_row(t, msg, Some(format!("Archive a session from its menu or with {}.", crate::commands::label(s.look, crate::commands::Cmd::Archive))), el()));
    }
    let search = row().w(if mac { 220.0 } else { 260.0 }).child(t.field(&s.archive_search, "Search archived", |s| &mut s.archive_search));
    col()
        .key("archived")
        .w_full()
        .gap(if mac { 6.0 } else { 10.0 })
        .child(row().w_full().gap(8.0).center_y().child(t.section_title(if mac { "Archived sessions" } else { "Archived Sessions" })).child(el().grow(1.0)).child(search))
        .child(t.group(rows, if mac { 12.0 } else { 0.0 }))
        .child(footnote(t, "Archived sessions keep their transcript; open one to read it, or resume it to carry on where it stopped. They can't be deleted: the event log is append-only."))
}
