//! Workspace memory (protocol 26): a living Markdown notebook of timeless
//! project knowledge (one short `brief` page plus Topic Pages) shared by every
//! agent in a workspace, maintained via immediate in-session updates and
//! automatic background consolidation, with a reversible changelog.

use crate::bridge::Tag;
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::{App, Screen};
use crate::settings::footnote;
use crate::sheet::scrim;
use crate::view::{clip, now_ms, when_label};
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextEdit, TextStyle, Tx};
use serde_json::{json, Value};
use std::collections::HashSet;

/// Which tab the Memory screen is showing for the selected workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemTab {
    #[default]
    Pages,
    History,
}

/// What a memory RPC reply is for.
#[derive(Debug, Clone, PartialEq)]
pub enum MemTag {
    /// The `gen`-th `memory.pages` for the screen: only the latest answer is shown.
    Pages(u64),
    /// `memory.revisions` for the selected workspace.
    Revisions(u64),
    /// `memory.page_save`: answered with `MemoryPageSaveResult`.
    Saved { what: String },
    /// `memory.page_delete`: answered with `MemoryRevision`.
    Deleted,
    /// `memory.revert` from the History tab.
    Reverted(String),
    /// `memory.revert` from an in-session `memory_write` card's Undo button.
    Undo(String),
    /// `memory.consolidate`.
    Consolidate,
}

/// What the inline editor is currently editing.
#[derive(Debug, Clone, PartialEq)]
pub enum Editing {
    /// Creating or editing the `brief` page.
    Brief,
    /// Creating a new topic page.
    NewTopic,
    /// Editing an existing topic page by slug.
    Topic(String),
}

/// The Memory screen's state, and what the rest of the app knows of memories.
#[derive(Default)]
pub struct Mem {
    /// The workspace currently shown on the Memory screen.
    pub ws: Option<String>,
    /// Active tab: Pages or History.
    pub tab: MemTab,
    /// Current workspace's Brief + Topic Pages + consolidation status.
    pub pages: MemoryPagesResult,
    pub loaded: bool,
    pub load_error: Option<String>,
    /// Counts `memory.pages` calls so stale search replies are dropped.
    pub gen: u64,
    pub search: TextEdit,
    pub search_due: Option<std::time::Instant>,
    /// Expanded topic page slugs on the Pages tab.
    pub expanded_pages: HashSet<String>,
    /// Active inline editor, if any.
    pub editing: Option<Editing>,
    pub edit_slug: TextEdit,
    pub edit_title: TextEdit,
    pub edit_summary: TextEdit,
    pub edit_body: TextEdit,
    pub edit_version: Option<i64>,
    /// Slug awaiting delete confirmation.
    pub confirm_delete: Option<String>,
    /// Changelog revisions for the selected workspace.
    pub revisions: Vec<MemoryRevision>,
    pub revisions_loaded: bool,
    pub revisions_gen: u64,
    /// Revision IDs with expanded diff details.
    pub expanded_revs: HashSet<String>,
    /// Revision IDs currently being reverted in History.
    pub reverting: HashSet<String>,
    /// Whether a manual `memory.consolidate` request is in flight.
    pub consolidating_req: bool,
    /// In-session `memory_write` revisions currently being undone / already undone.
    pub undoing: HashSet<String>,
    pub undone: HashSet<String>,
    /// RPC calls recorded when no bridge is attached (unit tests).
    pub calls: Vec<(&'static str, Value)>,
}

impl Mem {
    /// Reset host-derived state on disconnect; keep the selected workspace.
    pub fn reset(&mut self) {
        let ws = self.ws.take();
        *self = Mem { ws, ..Default::default() };
    }
}

fn agent_name(a: Option<&str>) -> Option<String> {
    let a = a?;
    Some(
        AgentKind::parse(a)
            .map(|k| k.display_name().to_string())
            .unwrap_or_else(|| a.to_string()),
    )
}

pub fn actor_label(actor: MemoryActor, agent: Option<&str>, session_count: usize) -> String {
    match actor {
        MemoryActor::User => "You".into(),
        MemoryActor::Agent => agent_name(agent).unwrap_or_else(|| "An agent".into()),
        MemoryActor::Consolidation => {
            let who = agent_name(agent);
            if session_count > 0 {
                let s = if session_count == 1 { "session" } else { "sessions" };
                match who {
                    Some(a) => format!("Consolidated {session_count} {s} · {a}"),
                    None => format!("Consolidated {session_count} {s}"),
                }
            } else {
                match who {
                    Some(a) => format!("Consolidated · {a}"),
                    None => "Consolidated".into(),
                }
            }
        }
    }
}

/// The chip on a session's first message: "Workspace memory · Brief + 5 topics", etc.
pub fn chip_text(u: MemoryUsed) -> String {
    if u.brief || u.topics > 0 {
        let topics = match u.topics {
            0 => String::new(),
            1 => "1 topic".into(),
            n => format!("{n} topics"),
        };
        match (u.brief, topics.is_empty()) {
            (true, false) => format!("Workspace memory · Brief + {topics}"),
            (true, true) => "Workspace memory · Brief".into(),
            (false, false) => format!("Workspace memory · {topics}"),
            (false, true) => "Workspace memory".into(),
        }
    } else if u.included > 0 {
        if u.included == u.total || u.total == 0 {
            format!("Workspace memory · {}", u.included)
        } else {
            format!("Workspace memory · {} of {}", u.included, u.total)
        }
    } else {
        "Workspace memory".into()
    }
}

/// What a session started with: the message its first turn began with (by seq),
/// and its `MemoryUsed`.
pub fn used_at(events: &[Event]) -> Option<(i64, MemoryUsed)> {
    let e = events.iter().find(|e| {
        e.kind == EventType::SessionState
            && e.payload["state"] == "running"
            && e.payload["memory"].is_object()
    })?;
    let used: MemoryUsed = serde_json::from_value(e.payload["memory"].clone()).ok()?;
    let seq = e.payload["prompt_seq"]
        .as_i64()
        .or_else(|| events.iter().find(|p| p.kind == EventType::Prompt).map(|p| p.seq))?;
    Some((seq, used))
}

/// A completed `agenthost__memory_write` call: the `revision_id` it recorded (for Undo).
pub fn saved_revision(call: &Value, result: Option<&Event>) -> Option<String> {
    if call["name"] != "memory_write" || call["connector_id"] != BUILTIN_CONNECTOR_ID {
        return None;
    }
    let r = &result?.payload;
    if r["status"] != "completed" {
        return None;
    }
    r["revision_id"].as_str().map(str::to_string)
}

/// An agent's `memory_write` call stays visible rather than folding into steps,
/// so its Undo button stays in view.
pub fn is_write_call(e: &Event) -> bool {
    e.kind == EventType::ToolCall
        && e.payload["name"] == "memory_write"
        && e.payload["connector_id"] == BUILTIN_CONNECTOR_ID
}

impl App {
    /// The host supports the workspace memory notebook (protocol 26).
    pub fn host_has_memory(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.protocol_version >= 26)
    }

    fn mem_call(&mut self, tag: MemTag, method: &'static str, params: Value) {
        if self.bridge.is_some() {
            self.call(Tag::Memory(tag), method, params);
        } else {
            self.mem.calls.push((method, params));
        }
    }

    fn default_memory_ws(&self) -> Option<String> {
        let live = |id: &String| self.workspace(id).is_some();
        self.mem
            .ws
            .clone()
            .filter(live)
            .or_else(|| {
                self.workspaces
                    .iter()
                    .find(|w| w.kind != WorkspaceKind::Scratch)
                    .map(|w| w.workspace_id.clone())
            })
            .or_else(|| self.workspaces.first().map(|w| w.workspace_id.clone()))
    }

    /// Open the Memory screen on `ws`, else the workspace shown last.
    pub fn open_memory(&mut self, ws: Option<&str>) {
        if self.screen == Screen::Notes {
            self.save_note();
        }
        self.close_overlays();
        self.session_rename = None;
        self.screen = Screen::Memory;
        let ws = ws.map(str::to_string).or_else(|| self.default_memory_ws());
        match ws {
            Some(ws) if self.mem.ws.as_deref() != Some(ws.as_str()) => self.pick_memory_ws(&ws),
            _ => {
                self.memory_refresh();
                if self.mem.tab == MemTab::History {
                    self.memory_refresh_revisions();
                }
            }
        }
    }

    /// Switch the Memory screen to another workspace.
    pub fn pick_memory_ws(&mut self, ws: &str) {
        self.menu = None;
        if self.mem.ws.as_deref() != Some(ws) {
            self.mem.editing = None;
            self.mem.confirm_delete = None;
            self.mem.expanded_pages.clear();
            self.mem.expanded_revs.clear();
            self.mem.pages = MemoryPagesResult::default();
            self.mem.revisions.clear();
            self.mem.loaded = false;
            self.mem.revisions_loaded = false;
            self.mem.load_error = None;
        }
        self.mem.ws = Some(ws.to_string());
        self.memory_refresh();
        if self.mem.tab == MemTab::History {
            self.memory_refresh_revisions();
        }
    }

    pub fn set_memory_tab(&mut self, tab: MemTab) {
        self.mem.tab = tab;
        if tab == MemTab::History {
            self.memory_refresh_revisions();
        } else {
            self.memory_refresh();
        }
    }

    /// Fetch the selected workspace's Brief + Topic Pages (and search query if any).
    pub fn memory_refresh(&mut self) {
        let Some(ws) = self.mem.ws.clone() else { return };
        self.mem.search_due = None;
        self.mem.gen += 1;
        let mut p = json!({"workspace_id": ws});
        let q = self.mem.search.text.trim();
        if !q.is_empty() {
            p["query"] = json!(q);
        }
        self.mem_call(MemTag::Pages(self.mem.gen), m::MEMORY_PAGES, p);
    }

    /// Fetch the selected workspace's revision changelog.
    pub fn memory_refresh_revisions(&mut self) {
        let Some(ws) = self.mem.ws.clone() else { return };
        self.mem.revisions_gen += 1;
        self.mem_call(
            MemTag::Revisions(self.mem.revisions_gen),
            m::MEMORY_REVISIONS,
            json!({"workspace_id": ws, "limit": 50}),
        );
    }

    pub fn memory_search_edited(&mut self, now: std::time::Instant) {
        self.mem.search_due = Some(now + crate::model::SEARCH_DEBOUNCE);
    }

    pub fn memory_search_if_due(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        let due = self.mem.search_due?;
        if now < due {
            return Some(due - now);
        }
        self.memory_refresh();
        None
    }

    pub fn toggle_memory_page(&mut self, slug: &str) {
        if !self.mem.expanded_pages.remove(slug) {
            self.mem.expanded_pages.insert(slug.to_string());
        }
    }

    pub fn toggle_memory_rev_diff(&mut self, rev_id: &str) {
        if !self.mem.expanded_revs.remove(rev_id) {
            self.mem.expanded_revs.insert(rev_id.to_string());
        }
    }

    /// Start editing the workspace Brief.
    pub fn edit_memory_brief(&mut self) {
        self.menu = None;
        self.mem.tab = MemTab::Pages;
        let (body, ver) = match &self.mem.pages.brief {
            Some(b) => (b.body.clone(), Some(b.version)),
            None => (String::new(), None),
        };
        self.mem.editing = Some(Editing::Brief);
        self.mem.edit_slug = TextEdit::new(BRIEF_SLUG);
        self.mem.edit_title = TextEdit::new("Brief");
        self.mem.edit_summary = TextEdit::new("");
        self.mem.edit_body = TextEdit::new(&body);
        self.mem.edit_body.focused = true;
        self.mem.edit_version = ver;
    }

    /// Start creating a new topic page.
    pub fn new_memory_topic(&mut self) {
        self.menu = None;
        self.mem.tab = MemTab::Pages;
        self.mem.editing = Some(Editing::NewTopic);
        self.mem.edit_slug = TextEdit::new("");
        self.mem.edit_title = TextEdit::new("");
        self.mem.edit_title.focused = true;
        self.mem.edit_summary = TextEdit::new("");
        self.mem.edit_body = TextEdit::new("");
        self.mem.edit_version = None;
    }

    /// Start editing an existing topic page by slug.
    pub fn edit_memory_topic(&mut self, slug: &str) {
        let Some(p) = self.mem.pages.topics.iter().find(|p| p.slug == slug).cloned() else {
            return;
        };
        self.menu = None;
        self.mem.tab = MemTab::Pages;
        self.mem.editing = Some(Editing::Topic(p.slug.clone()));
        self.mem.edit_slug = TextEdit::new(&p.slug);
        self.mem.edit_title = TextEdit::new(&p.title);
        self.mem.edit_summary = TextEdit::new(&p.summary);
        self.mem.edit_body = TextEdit::new(&p.body);
        self.mem.edit_body.focused = true;
        self.mem.edit_version = Some(p.version);
    }

    pub fn cancel_memory_edit(&mut self) {
        self.mem.editing = None;
        self.menu = None;
    }

    pub fn memory_edit_ready(&self) -> bool {
        let Some(ed) = &self.mem.editing else { return false };
        let has_body = !self.mem.edit_body.text.trim().is_empty();
        match ed {
            Editing::Brief => has_body,
            Editing::NewTopic => {
                has_body
                    && !self.mem.edit_title.text.trim().is_empty()
                    && !self.mem.edit_summary.text.trim().is_empty()
            }
            Editing::Topic(_) => {
                has_body
                    && !self.mem.edit_title.text.trim().is_empty()
                    && !self.mem.edit_summary.text.trim().is_empty()
            }
        }
    }

    pub fn save_memory_edit(&mut self) {
        if !self.memory_edit_ready() {
            return;
        }
        let Some(ws) = self.mem.ws.clone() else { return };
        let Some(ed) = self.mem.editing.take() else { return };
        let body = self.mem.edit_body.text.trim().to_string();
        let (slug, title, summary) = match ed {
            Editing::Brief => (BRIEF_SLUG.to_string(), "Brief".to_string(), String::new()),
            Editing::NewTopic => {
                let title = self.mem.edit_title.text.trim().to_string();
                let raw_slug = self.mem.edit_slug.text.trim();
                let slug = if raw_slug.is_empty() { title.clone() } else { raw_slug.to_string() };
                let summary = self.mem.edit_summary.text.trim().to_string();
                (slug, title, summary)
            }
            Editing::Topic(slug) => (
                slug,
                self.mem.edit_title.text.trim().to_string(),
                self.mem.edit_summary.text.trim().to_string(),
            ),
        };
        let mut params = json!({
            "workspace_id": ws,
            "slug": slug,
            "title": title,
            "summary": summary,
            "body": body,
        });
        if let Some(v) = self.mem.edit_version {
            params["expected_version"] = json!(v);
        }
        self.mem_call(MemTag::Saved { what: format!("Save {title}") }, m::MEMORY_PAGE_SAVE, params);
    }

    /// Delete a page: asks confirmation first, then deletes it (reversible in History).
    pub fn delete_memory_page(&mut self, slug: &str) {
        if self.mem.confirm_delete.as_deref() != Some(slug) {
            self.menu = None;
            self.mem.confirm_delete = Some(slug.to_string());
            return;
        }
        self.mem.confirm_delete = None;
        let Some(ws) = self.mem.ws.clone() else { return };
        if self.mem.editing == Some(Editing::Topic(slug.to_string()))
            || (slug == BRIEF_SLUG && self.mem.editing == Some(Editing::Brief))
        {
            self.mem.editing = None;
        }
        self.mem_call(
            MemTag::Deleted,
            m::MEMORY_PAGE_DELETE,
            json!({"workspace_id": ws, "slug": slug}),
        );
    }

    /// Trigger a manual consolidation pass for the selected workspace.
    pub fn consolidate_memory_now(&mut self) {
        let Some(ws) = self.mem.ws.clone() else { return };
        if self.mem.consolidating_req || self.mem.pages.consolidating {
            return;
        }
        self.mem.consolidating_req = true;
        self.mem_call(MemTag::Consolidate, m::MEMORY_CONSOLIDATE, json!({"workspace_id": ws}));
    }

    /// Revert a revision from the History tab.
    pub fn revert_memory_revision(&mut self, revision_id: &str) {
        if !self.mem.reverting.insert(revision_id.to_string()) {
            return;
        }
        self.mem_call(
            MemTag::Reverted(revision_id.to_string()),
            m::MEMORY_REVERT,
            json!({"revision_id": revision_id}),
        );
    }

    /// Undo an agent's in-session `memory_write` by reverting its revision.
    pub fn undo_memory_write(&mut self, revision_id: &str) {
        if self.mem.undone.contains(revision_id) || !self.mem.undoing.insert(revision_id.to_string()) {
            return;
        }
        self.mem_call(
            MemTag::Undo(revision_id.to_string()),
            m::MEMORY_REVERT,
            json!({"revision_id": revision_id}),
        );
    }

    pub(crate) fn memory_reply(&mut self, tag: MemTag, result: Result<Value, RpcError>) {
        match (tag, result) {
            (MemTag::Pages(gen), r) if gen == self.mem.gen => {
                self.mem.loaded = true;
                match r {
                    Ok(v) => {
                        self.mem.pages = serde_json::from_value(v).unwrap_or_default();
                        self.mem.load_error = None;
                    }
                    Err(e) => {
                        self.mem.pages = MemoryPagesResult::default();
                        self.mem.load_error = Some(e.message);
                    }
                }
            }
            (MemTag::Pages(_), _) => {}
            (MemTag::Revisions(gen), r) if gen == self.mem.revisions_gen => {
                self.mem.revisions_loaded = true;
                match r {
                    Ok(v) => {
                        self.mem.revisions = serde_json::from_value(v).unwrap_or_default();
                    }
                    Err(e) => {
                        self.error = Some(format!("Could not load memory history: {}", e.message));
                    }
                }
            }
            (MemTag::Revisions(_), _) => {}
            (MemTag::Saved { .. }, Ok(_)) => {
                self.memory_refresh();
                if self.mem.tab == MemTab::History {
                    self.memory_refresh_revisions();
                }
            }
            (MemTag::Saved { what }, Err(e)) => {
                self.error = Some(format!("{what} failed: {}", e.message));
                self.memory_refresh();
            }
            (MemTag::Deleted, Ok(_)) => {
                self.memory_refresh();
                if self.mem.tab == MemTab::History {
                    self.memory_refresh_revisions();
                }
            }
            (MemTag::Deleted, Err(e)) => {
                self.error = Some(format!("Delete page failed: {}", e.message));
                self.memory_refresh();
            }
            (MemTag::Reverted(id), Ok(_)) => {
                self.mem.reverting.remove(&id);
                self.memory_refresh();
                self.memory_refresh_revisions();
            }
            (MemTag::Reverted(id), Err(e)) => {
                self.mem.reverting.remove(&id);
                self.error = Some(format!("Revert failed: {}", e.message));
            }
            (MemTag::Undo(id), Ok(_)) => {
                self.mem.undoing.remove(&id);
                self.mem.undone.insert(id);
            }
            (MemTag::Undo(id), Err(e)) => {
                self.mem.undoing.remove(&id);
                self.error = Some(format!("Could not undo the memory update: {}", e.message));
            }
            (MemTag::Consolidate, Ok(v)) => {
                self.mem.consolidating_req = false;
                if let Ok(r) = serde_json::from_value::<MemoryConsolidateResult>(v) {
                    if r.started {
                        self.mem.pages.consolidating = true;
                    }
                }
                self.memory_refresh();
            }
            (MemTag::Consolidate, Err(e)) => {
                self.mem.consolidating_req = false;
                self.error = Some(format!("Consolidation failed: {}", e.message));
            }
        }
    }

    pub(crate) fn on_memory_changed(&mut self, ch: MemoryChanged) {
        if self.mem.ws.as_deref() == Some(ch.workspace_id.as_str()) {
            self.mem.pages.consolidating = ch.consolidating;
            if self.screen == Screen::Memory {
                self.memory_refresh();
                if self.mem.tab == MemTab::History || ch.revision_id.is_some() {
                    self.memory_refresh_revisions();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The screen
// ---------------------------------------------------------------------------

fn ws_name(s: &App, id: &str) -> String {
    match s.workspace(id) {
        Some(w) if w.kind == WorkspaceKind::Scratch => "Quick tasks".into(),
        Some(w) => w.name.clone(),
        None => "A removed workspace".into(),
    }
}

/// The toolbar's subtitle on the Memory screen.
pub fn summary(s: &App) -> String {
    let Some(ws) = s.mem.ws.as_deref() else { return String::new() };
    let topics = s.mem.pages.topics.len();
    let has_brief = s.mem.pages.brief.is_some();
    let mut parts = vec![ws_name(s, ws)];
    match (has_brief, topics) {
        (true, 0) => parts.push("Brief".into()),
        (true, 1) => parts.push("Brief · 1 topic".into()),
        (true, n) => parts.push(format!("Brief · {n} topics")),
        (false, 1) => parts.push("1 topic".into()),
        (false, n) if n > 1 => parts.push(format!("{n} topics")),
        _ => {}
    }
    if s.mem.pages.consolidating {
        parts.push("Consolidating…".into());
    }
    parts.join(" · ")
}

pub fn screen(s: &App, t: &Theme) -> El {
    if s.info.is_some() && !s.host_has_memory() {
        return col()
            .key("memory")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .gap(10.0)
            .px(24.0)
            .child(icon(&ic::MEMORY, 40.0).color(t.text3))
            .child(text("Update AgentOS").font(TextStyle::new(15.0, MEDIUM)).color(t.text))
            .child(
                t.small("This host needs an update for the workspace memory notebook. Update agenthostd to keep a shared Brief and Topic Pages for each workspace.")
                    .wrap_anywhere()
                    .align(rune::Align::Center)
                    .max_w(420.0),
            );
    }
    let mac = t.mac();
    let head = row()
        .w_full()
        .h(if mac { 40.0 } else { 46.0 })
        .px(if mac { 16.0 } else { 14.0 })
        .gap(8.0)
        .center_y()
        .child(t.section_title("Workspaces"));
    let mut list = col()
        .key("memory-ws-list")
        .w_full()
        .px(if mac { 10.0 } else { 6.0 })
        .pb(8.0)
        .gap(if mac { 2.0 } else { 4.0 })
        .role("list")
        .focus_group();
    let mut ws: Vec<&Workspace> = s.workspaces.iter().collect();
    ws.sort_by_key(|w| w.kind == WorkspaceKind::Scratch);
    for w in ws {
        list = list.child(ws_row(s, t, w));
    }
    let mut left = col()
        .key("memory-pane")
        .w(if mac { 260.0 } else { 280.0 })
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(list));
    left = if mac {
        left.fill(Color::WHITE.alpha(0.02)).border_sides([0.0, 0.5, 0.0, 0.0], t.sep)
    } else {
        left.border_sides([0.0, 1.0, 0.0, 0.0], Color::BLACK.alpha(0.35))
    };
    let detail = col()
        .key("memory-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(row().w_full().px(24.0).pt(20.0).pb(28.0).justify_center().child(detail(s, t).w_full().max_w(t.column)));
    row().key("memory").w_full().grow(1.0).min_h(0.0).child(left).child(detail)
}

fn ws_row(s: &App, t: &Theme, w: &Workspace) -> El {
    let mac = t.mac();
    let id = w.workspace_id.clone();
    let selected = s.mem.ws.as_deref() == Some(id.as_str());
    let name = ws_name(s, &id);
    let mut r = row()
        .key(format!("memory-ws-{id}"))
        .w_full()
        .gap(if mac { 9.0 } else { 10.0 })
        .px(if mac { 10.0 } else { 12.0 })
        .py(if mac { 7.0 } else { 9.0 })
        .center_y()
        .radius(t.row_radius)
        .role("listitem")
        .label(name.clone())
        .focusable(true)
        .on_press(move |s: &mut App| s.pick_memory_ws(&id))
        .child(row().size(16.0, 16.0).center().child(icon(&ic::FOLDER, 13.0).color(t.text2)))
        .child(
            text(name)
                .font(TextStyle { weight: if selected && !mac { MEDIUM } else { 400.0 }, ..t.font() })
                .color(t.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if !w.memory.enabled {
        r = r.child(t.faint("Off"));
    }
    if selected {
        r.fill(if mac { t.accent.alpha(0.22) } else { t.row_selected })
    } else {
        r.hover(t.row_hover)
    }
}

fn tab_pill(t: &Theme, key: &str, label: &str, active: bool, on_press: impl Fn(&mut App) + 'static) -> El {
    let mut b = row()
        .key(key.to_string())
        .h(26.0)
        .px(10.0)
        .center()
        .radius(t.btn_radius)
        .role("tab")
        .label(label.to_string())
        .focusable(true)
        .on_press(on_press)
        .child(
            text(label.to_string())
                .font(TextStyle::new(t.fs_small, if active { MEDIUM } else { 400.0 }))
                .color(if active { t.text } else { t.text2 }),
        );
    if active {
        b = b.fill(Color::WHITE.alpha(0.11));
    } else {
        b = b.hover(Color::WHITE.alpha(0.06));
    }
    b
}

fn detail(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let Some(ws) = s.mem.ws.clone() else {
        return col()
            .key("memory-none")
            .w_full()
            .pt(60.0)
            .center()
            .gap(10.0)
            .child(icon(&ic::MEMORY, 40.0).color(t.text3))
            .child(text("No Workspace").font(TextStyle::new(15.0, MEDIUM)).color(t.text))
            .child(t.small("Add a workspace to keep a memory notebook for it.").wrap_anywhere().align(rune::Align::Center).max_w(420.0));
    };
    let enabled = s.workspace(&ws).is_none_or(|w| w.memory.enabled);
    let busy = s.mem.pages.consolidating || s.mem.consolidating_req;
    let now = now_ms();

    let tabs = row()
        .gap(2.0)
        .padding(2.0)
        .radius(t.btn_radius + 2.0)
        .fill(Color::WHITE.alpha(0.05))
        .child(tab_pill(t, "memory-tab-pages", "Pages", s.mem.tab == MemTab::Pages, |s| s.set_memory_tab(MemTab::Pages)))
        .child(tab_pill(t, "memory-tab-history", "History", s.mem.tab == MemTab::History, |s| s.set_memory_tab(MemTab::History)));

    let consolidate_label = if busy { "Consolidating…" } else { "Consolidate" };
    let mut header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(ws_name(s, &ws)).font(TextStyle::new(15.0, MEDIUM)).color(t.text).truncate().grow(1.0).min_w(0.0))
        .child(tabs)
        .child(
            t.button(consolidate_label, Btn::Default, None, |s| s.consolidate_memory_now())
                .key("memory-consolidate")
                .disabled(busy || !enabled)
                .opacity(if busy || !enabled { 0.55 } else { 1.0 }),
        )
        .child(
            t.icon_button(&ic::PLUS, if mac { 14.0 } else { 16.0 }, "New Topic Page", |s: &mut App, _: &mut Tx| s.new_memory_topic())
                .key("new-memory-topic"),
        );
    header = header.min_w(0.0);

    let mut c = col().key("memory-ws").w_full().gap(if mac { 10.0 } else { 12.0 }).child(header);

    if !enabled {
        c = c.child(
            t.small("Memory is off here: new sessions don't get the Brief or Topic Index, and agents can't read or update pages. Turn it on in Workspace Settings.")
                .wrap_anywhere()
                .key("memory-off"),
        );
    }

    // Quiet consolidation status line.
    let mut status_parts: Vec<String> = vec![];
    if busy {
        status_parts.push("Consolidating recent sessions in the background…".into());
    } else if s.mem.pages.pending_sessions > 0 {
        let n = s.mem.pages.pending_sessions;
        status_parts.push(format!("{n} substantive session{} since last consolidation (auto-runs at {CONSOLIDATE_THRESHOLD})", if n == 1 { "" } else { "s" }));
    }
    if let Some(ts) = s.mem.pages.last_consolidated_at {
        status_parts.push(format!("Last consolidated {}", when_label(ts, now, s.look)));
    }
    if !status_parts.is_empty() {
        c = c.child(t.faint(status_parts.join(" · ")).wrap_anywhere().key("memory-status"));
    }
    if let Some(err) = &s.mem.pages.last_error {
        c = c.child(t.small(format!("Last consolidation error: {err}")).color(t.danger).wrap_anywhere().key("memory-consolidate-error"));
    }

    match s.mem.tab {
        MemTab::Pages => pages_view(s, t, c, now),
        MemTab::History => history_view(s, t, c, now),
    }
}

fn pages_view(s: &App, t: &Theme, mut c: El, now: i64) -> El {
    let q = s.mem.search.text.trim();
    let has_any = s.mem.pages.brief.is_some() || !s.mem.pages.topics.is_empty();
    let bare = s.mem.loaded && q.is_empty() && s.mem.load_error.is_none() && s.mem.editing.is_none() && !has_any;
    if bare {
        return c.child(empty_pages(t));
    }

    c = c.child(el().h(2.0)).child(search_field(s, t));

    if let Some(e) = &s.mem.load_error {
        return c.child(t.small(format!("Could not load memory: {e}")).color(t.danger).wrap_anywhere());
    }

    // Workspace Brief section (shown when not filtering, or when brief matched search).
    if q.is_empty() || s.mem.pages.brief.is_some() || s.mem.editing == Some(Editing::Brief) {
        c = c.child(el().h(2.0)).child(t.group_title("Workspace Brief"));
        let brief_el = if s.mem.editing == Some(Editing::Brief) {
            page_editor(s, t, true, "Save Brief").key("memory-brief-editor")
        } else if let Some(b) = &s.mem.pages.brief {
            brief_card(s, t, b, now)
        } else {
            pad(
                t,
                row()
                    .key("memory-brief-empty")
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .child(
                        t.small("Always injected at the start of every session. Keep it short: standing rules, key invariants, and top gotchas.")
                            .wrap_anywhere()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(t.button("Write Brief", Btn::Default, None, |s| s.edit_memory_brief()).key("memory-write-brief")),
            )
        };
        c = c.child(t.group(vec![brief_el], 0.0).key("memory-brief-group"));
    }

    // Topic Pages section.
    let mut topic_rows: Vec<El> = vec![];
    if s.mem.editing == Some(Editing::NewTopic) {
        topic_rows.push(page_editor(s, t, false, "Create Page").key("memory-new-topic-editor"));
    }
    for page in &s.mem.pages.topics {
        if s.mem.editing == Some(Editing::Topic(page.slug.clone())) {
            topic_rows.push(page_editor(s, t, false, "Save Page").key(format!("memory-edit-page-{}", page.slug)));
        } else {
            topic_rows.push(topic_row(s, t, page, now));
        }
    }

    if !topic_rows.is_empty() {
        c = c
            .child(el().h(4.0))
            .child(t.group_title(format!("Topic Pages ({}/{MAX_TOPICS_PER_WORKSPACE})", s.mem.pages.topics.len())))
            .child(t.group(topic_rows, 0.0).key("memory-topics-list"));
    } else if !q.is_empty() && s.mem.pages.brief.is_none() {
        c = c.child(t.small(format!("No memory pages match \u{201c}{}\u{201d}.", clip(q, 60))).wrap_anywhere().key("memory-no-match"));
    }

    c.child(footnote(
        t,
        "Every session starts with the Brief and a one-line Topic Index; agents read full Topic Pages on demand and can update them immediately. Every change is reversible in History.",
    ))
}

fn brief_card(s: &App, t: &Theme, b: &MemoryPage, now: i64) -> El {
    let mac = t.mac();
    let size = if mac { 14.0 } else { 16.0 };
    let meta = format!(
        "v{} · {} · {}",
        b.version,
        actor_label(b.updated_by, b.agent.as_deref(), 0),
        when_label(b.updated_at, now, s.look)
    );
    let top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(t.faint(meta).truncate().grow(1.0).min_w(0.0))
        .child(t.icon_button(&ic::COMPOSE, size, "Edit Brief", |s: &mut App, _: &mut Tx| s.edit_memory_brief()).key("memory-edit-brief"))
        .child(
            t.icon_button_tinted(&ic::TRASH, size, "Clear Brief…", t.danger, |s: &mut App, _: &mut Tx| s.delete_memory_page(BRIEF_SLUG))
                .key("memory-delete-brief"),
        );
    let body = text(b.body.clone()).font(t.font()).color(t.text).wrap_anywhere().selectable(true);
    pad(t, col().key("memory-brief").gap(6.0).child(top).child(body))
}

fn topic_row(s: &App, t: &Theme, p: &MemoryPage, now: i64) -> El {
    let mac = t.mac();
    let size = if mac { 14.0 } else { 16.0 };
    let slug = p.slug.clone();
    let expanded = s.mem.expanded_pages.contains(&slug);
    let s_toggle = slug.clone();
    let s_edit = slug.clone();
    let s_del = slug.clone();

    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(if expanded { &ic::CHEVRON_D } else { &ic::CHEVRON_R }, 10.0).color(t.text3))
        .child(text(p.title.clone()).font(TextStyle { weight: MEDIUM, ..t.font() }).color(t.text).truncate())
        .child(t.faint(format!("{} · v{}", p.slug, p.version)).truncate().grow(1.0).min_w(0.0))
        .child(t.icon_button(&ic::COMPOSE, size, "Edit Page", move |s: &mut App, _: &mut Tx| s.edit_memory_topic(&s_edit)).key(format!("memory-edit-{slug}")))
        .child(
            t.icon_button_tinted(&ic::TRASH, size, "Delete Page…", t.danger, move |s: &mut App, _: &mut Tx| s.delete_memory_page(&s_del))
                .key(format!("memory-delete-{slug}")),
        );

    let mut inner = col()
        .key(format!("memory-page-{slug}"))
        .role("listitem")
        .label(p.title.clone())
        .gap(4.0)
        .focusable(true)
        .on_press(move |s: &mut App| s.toggle_memory_page(&s_toggle))
        .child(head);
    if !p.summary.is_empty() {
        inner = inner.child(t.small(p.summary.clone()).wrap_anywhere().pl(18.0));
    }
    if expanded {
        inner = inner
            .child(
                col()
                    .w_full()
                    .mt(4.0)
                    .ml(18.0)
                    .padding(10.0)
                    .radius(t.box_radius)
                    .fill(Color::WHITE.alpha(0.03))
                    .child(text(p.body.clone()).font(t.font()).color(t.text).wrap_anywhere().selectable(true)),
            )
            .child(
                t.faint(format!(
                    "{} · updated {}",
                    actor_label(p.updated_by, p.agent.as_deref(), 0),
                    when_label(p.updated_at, now, s.look)
                ))
                .pl(18.0)
                .pt(2.0),
            );
    }
    pad(t, inner)
}

fn history_view(s: &App, t: &Theme, mut c: El, now: i64) -> El {
    if !s.mem.revisions_loaded && s.mem.revisions.is_empty() {
        return c.child(t.faint("Loading history…").pt(16.0));
    }
    if s.mem.revisions.is_empty() {
        return c.child(
            col()
                .key("memory-history-empty")
                .w_full()
                .pt(40.0)
                .center()
                .gap(8.0)
                .child(icon(&ic::CLOCK, 32.0).color(t.text3))
                .child(text("No Changes Yet").font(TextStyle::new(15.0, MEDIUM)).color(t.text))
                .child(t.small("Every manual edit, agent update, and auto-consolidation appears here with one-click revert.").wrap_anywhere().align(rune::Align::Center).max_w(380.0)),
        );
    }
    let rows: Vec<El> = s.mem.revisions.iter().map(|r| revision_row(s, t, r, now)).collect();
    c = c
        .child(el().h(2.0))
        .child(t.group_title("Changelog"))
        .child(t.group(rows, 0.0).key("memory-revisions-list"))
        .child(footnote(t, "Reverting restores the prior version of every page changed in that revision and records a new changelog entry."));
    c
}

fn revision_row(s: &App, t: &Theme, r: &MemoryRevision, now: i64) -> El {
    let id = r.revision_id.clone();
    let expanded = s.mem.expanded_revs.contains(&id);
    let busy = s.mem.reverting.contains(&id);
    let reverted = r.reverted_by.is_some();

    let mut top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(actor_label(r.actor, r.agent.as_deref(), r.source_session_ids.len()))
                .font(TextStyle::new(t.fs_small, MEDIUM))
                .color(if r.actor == MemoryActor::Consolidation { t.accent_text } else { t.text2 }),
        )
        .child(t.faint(when_label(r.created_at, now, s.look)));
    if reverted {
        top = top.child(t.faint("· Reverted"));
    }
    top = top.child(el().grow(1.0));

    let id_diff = id.clone();
    if !r.changes.is_empty() {
        top = top.child(
            t.icon_act(&ic::DIFF, if expanded { "Hide diff" } else { "View diff" }, move |s| s.toggle_memory_rev_diff(&id_diff))
                .key(format!("memory-rev-diff-{id}")),
        );
    }
    if !reverted && !r.changes.is_empty() {
        let id_rev = id.clone();
        if busy {
            top = top.child(t.faint("Reverting…"));
        } else {
            top = top.child(
                t.icon_act(&ic::UNDO, "Revert this revision", move |s| s.revert_memory_revision(&id_rev))
                    .key(format!("memory-rev-revert-{id}")),
            );
        }
    }

    let summary_text = if r.summary.is_empty() { "Updated memory".to_string() } else { r.summary.clone() };
    let tags: Vec<String> = r
        .changes
        .iter()
        .map(|ch| {
            let sym = match ch.action {
                MemoryPageChangeKind::Created => "+",
                MemoryPageChangeKind::Updated => "~",
                MemoryPageChangeKind::Deleted => "-",
            };
            format!("{sym} {}", ch.slug)
        })
        .collect();

    let mut inner = col()
        .key(format!("memory-rev-{id}"))
        .role("listitem")
        .gap(4.0)
        .child(top)
        .child(text(summary_text).font(t.font()).color(if reverted { t.text2 } else { t.text }).wrap_anywhere());
    if !tags.is_empty() {
        inner = inner.child(t.faint(tags.join("  ·  ")).wrap_anywhere());
    }
    if expanded {
        for ch in &r.changes {
            inner = inner.child(change_diff(t, ch));
        }
    }
    pad(t, inner)
}

fn change_diff(t: &Theme, ch: &MemoryPageChange) -> El {
    let action = match ch.action {
        MemoryPageChangeKind::Created => "Created",
        MemoryPageChangeKind::Updated => "Updated",
        MemoryPageChangeKind::Deleted => "Deleted",
    };
    let mut box_el = col()
        .w_full()
        .mt(4.0)
        .padding(10.0)
        .gap(4.0)
        .radius(t.box_radius)
        .fill(Color::WHITE.alpha(0.03))
        .child(text(format!("{action} `{}`", ch.slug)).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text2));
    if let Some(before) = &ch.before {
        box_el = box_el
            .child(t.faint("Before:"))
            .child(text(clip(&before.body, 800)).font(t.font_small()).color(t.text2).wrap_anywhere().selectable(true));
    }
    if let Some(after) = &ch.after {
        box_el = box_el
            .child(t.faint("After:"))
            .child(text(clip(&after.body, 800)).font(t.font_small()).color(t.text).wrap_anywhere().selectable(true));
    }
    box_el
}

fn empty_pages(t: &Theme) -> El {
    col()
        .key("memory-empty")
        .w_full()
        .pt(40.0)
        .center()
        .gap(10.0)
        .child(icon(&ic::MEMORY, 40.0).color(t.text3))
        .child(text("No Memory Yet").font(TextStyle::new(15.0, MEDIUM)).color(t.text))
        .child(
            t.small("Timeless project knowledge shared by every agent here: a short Brief plus Topic Pages, updated automatically as sessions finish.")
                .wrap_anywhere()
                .align(rune::Align::Center)
                .max_w(380.0),
        )
        .child(
            row()
                .pt(6.0)
                .gap(8.0)
                .child(t.button("Write Brief", Btn::Primary, None, |s| s.edit_memory_brief()).key("empty-write-brief"))
                .child(t.button("New Topic", Btn::Default, None, |s| s.new_memory_topic()).key("empty-new-topic")),
        )
}

fn search_field(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let input = rune::text_input(&s.mem.search, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("memory-search-field")
        .label("Search memory pages")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Search pages", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.mem.search)
        .on_input_change(|s: &mut App, tx: &mut Tx| {
            s.memory_search_edited(std::time::Instant::now());
            tx.wake_after(crate::model::SEARCH_DEBOUNCE);
        })
        .on_submit(|s: &mut App, _: &mut Tx| s.memory_refresh());
    let mut field = row()
        .key("memory-search")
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
    if !s.mem.search.text.is_empty() {
        field = field.child(
            row()
                .key("memory-search-clear")
                .role("button")
                .label("Clear search")
                .help("Clear search")
                .on_press(|s: &mut App| {
                    s.mem.search.replace_text("");
                    s.memory_refresh();
                })
                .child(icon(&ic::XMARK_CIRCLE, 13.0).color(t.text3)),
        );
    }
    if s.mem.search.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }
    field
}

fn pad(t: &Theme, e: El) -> El {
    e.w_full().px(if t.mac() { 12.0 } else { 14.0 }).py(if t.mac() { 10.0 } else { 12.0 })
}

fn line_field(t: &Theme, edit: &TextEdit, key: &str, label: &str, placeholder: &str, access: fn(&mut App) -> &mut TextEdit) -> El {
    let mac = t.mac();
    let input = rune::text_input(edit, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key(key.to_string())
        .label(label.to_string())
        .w_full()
        .color(t.text)
        .placeholder(placeholder.to_string(), t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(access);
    let mut field = row()
        .role("textbox")
        .w_full()
        .px(if mac { 8.0 } else { 10.0 })
        .py(if mac { 6.0 } else { 8.0 })
        .center_y()
        .radius(t.box_radius)
        .fill(t.field)
        .child(input);
    if mac {
        field = field.border(0.5, t.field_border);
    }
    if edit.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }
    field
}

fn area_field(t: &Theme, edit: &TextEdit, key: &str, label: &str, placeholder: &str, access: fn(&mut App) -> &mut TextEdit) -> El {
    let mac = t.mac();
    let input = rune::text_input(edit, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.4).round()))
        .key(key.to_string())
        .wrap_anywhere()
        .label(label.to_string())
        .w_full()
        .color(t.text)
        .placeholder(placeholder.to_string(), t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(access);
    let mut field = row()
        .role("textbox")
        .w_full()
        .px(if mac { 8.0 } else { 10.0 })
        .py(if mac { 6.0 } else { 8.0 })
        .items_start()
        .radius(t.box_radius)
        .fill(t.field)
        .child(rune::auto_grow(input, 3, 14));
    if mac {
        field = field.border(0.5, t.field_border);
    }
    if edit.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }
    field
}

fn page_editor(s: &App, t: &Theme, is_brief: bool, save_label: &str) -> El {
    let ready = s.memory_edit_ready();
    let mut c = col().key("memory-editor").gap(8.0);
    if !is_brief {
        c = c.child(line_field(t, &s.mem.edit_title, "memory-edit-title", "Title", "Page title (e.g. Testing & CI)", |s| &mut s.mem.edit_title));
        if s.mem.editing == Some(Editing::NewTopic) {
            c = c.child(line_field(t, &s.mem.edit_slug, "memory-edit-slug", "Slug", "Slug (optional, e.g. testing-ci)", |s| &mut s.mem.edit_slug));
        }
        c = c.child(line_field(t, &s.mem.edit_summary, "memory-edit-summary", "Summary", "One-line summary for the Topic Index", |s| &mut s.mem.edit_summary));
    }
    let body_placeholder = if is_brief {
        "Standing rules, key invariants, and top gotchas (Markdown, up to 3,500 chars)"
    } else {
        "Timeless notes on this topic (Markdown, up to 6,000 chars)"
    };
    c = c.child(area_field(t, &s.mem.edit_body, "memory-edit-body", "Body", body_placeholder, |s| &mut s.mem.edit_body));
    let buttons = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().grow(1.0))
        .child(t.button("Cancel", Btn::Default, None, |s| s.cancel_memory_edit()).key("memory-edit-cancel"))
        .child(
            t.button(save_label, if ready { Btn::Primary } else { Btn::Default }, None, |s| s.save_memory_edit())
                .key("memory-edit-save")
                .disabled(!ready)
                .opacity(if ready { 1.0 } else { 0.5 }),
        );
    col().w_full().child(pad(t, c.child(buttons)))
}

/// Delete confirmation modal.
pub fn confirm(s: &App, t: &Theme) -> Option<El> {
    let slug = s.mem.confirm_delete.clone()?;
    let mac = t.mac();
    let label = if slug == BRIEF_SLUG {
        "Brief".to_string()
    } else {
        s.mem.pages.topics.iter().find(|p| p.slug == slug).map(|p| p.title.clone()).unwrap_or_else(|| slug.clone())
    };
    let title = format!("Delete \u{201c}{}\u{201d}?", clip(&label, 50));
    let cancel = |s: &mut App| s.mem.confirm_delete = None;
    let go = t.button("Delete", Btn::Destructive, None, move |s| s.delete_memory_page(&slug)).key("confirm-delete-memory").default_button();
    let buttons = row().w_full().gap(8.0).child(el().grow(1.0)).child(t.button("Cancel", Btn::Default, None, cancel).key("cancel-delete-memory")).child(go);
    let mut panel = col()
        .key("delete-memory-alert")
        .role("alertdialog")
        .label(title.clone())
        .w(if mac { 340.0 } else { 380.0 })
        .gap(if mac { 12.0 } else { 16.0 })
        .padding(if mac { 20.0 } else { 24.0 })
        .fill(t.float_fill)
        .backdrop_blur(30.0)
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.35))
        .shadow(24.0, 64.0, Color::BLACK.alpha(0.55))
        .box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .modal(true, cancel)
        .child(text(title).font(TextStyle::new(if mac { 13.0 } else { 16.0 }, MEDIUM)).color(t.text).wrap_anywhere())
        .child(t.small("Sessions won't see this page anymore. You can restore it anytime from History.").wrap_anywhere())
        .child(buttons);
    panel = if mac {
        panel.radius(t.dialog_radius).border(0.5, Color::WHITE.alpha(0.18))
    } else {
        panel.radius(t.dialog_radius).border(1.0, Color::BLACK.alpha(0.6))
    };
    Some(scrim("confirm-memory-layer", 0.32, cancel).center().child(panel))
}

// ---------------------------------------------------------------------------
// In a session
// ---------------------------------------------------------------------------

/// Under the message a session's first turn began with: what workspace memory
/// it received (Brief + Topic Index). Opens the workspace's Memory screen.
pub fn chip(s: &App, e: &Event, t: &Theme) -> Option<El> {
    let events = &s.transcripts.get(&e.session_id)?.events;
    let (seq, used) = used_at(events).filter(|(seq, _)| *seq == e.seq)?;
    let ws = s.session(&e.session_id)?.workspace_id.clone();
    let label = chip_text(used);
    Some(
        row()
            .key(format!("memory-chip-{seq}"))
            .gap(5.0)
            .center_y()
            .px(8.0)
            .h(22.0)
            .radius(11.0)
            .fill(Color::WHITE.alpha(0.06))
            .role("button")
            .label(label.clone())
            .help("Show this workspace's memory")
            .focusable(true)
            .hover(Color::WHITE.alpha(0.10))
            .on_press(move |s: &mut App| s.open_memory(Some(&ws)))
            .child(icon(&ic::MEMORY, 11.0).color(t.text2))
            .child(text(label).font(TextStyle::new(t.fs_small, 400.0)).color(t.text2)),
    )
}

/// Under an agent's `memory_write` tool card: Undo (reverts the revision).
pub fn undo_line(s: &App, revision_id: &str, t: &Theme) -> El {
    let mac = t.mac();
    let mut r = row()
        .key(format!("memory-undo-line-{revision_id}"))
        .w_full()
        .gap(8.0)
        .px(if mac { 12.0 } else { 10.0 })
        .py(if mac { 6.0 } else { 4.0 })
        .center_y();
    if s.mem.undone.contains(revision_id) {
        r = r
            .child(icon(&ic::REOPEN, 12.0).color(t.text3))
            .child(t.faint("Reverted workspace memory update").key(format!("memory-undone-{revision_id}")));
    } else {
        r = r
            .child(icon(&ic::MEMORY, 12.0).color(t.text3))
            .child(t.faint("Updated workspace memory"))
            .child(el().grow(1.0));
        if s.mem.undoing.contains(revision_id) {
            r = r.child(t.faint("Reverting…"));
        } else {
            let id = revision_id.to_string();
            r = r.child(
                t.icon_act(&ic::UNDO, "Undo: revert this memory update", move |s| s.undo_memory_write(&id))
                    .key(format!("memory-undo-{revision_id}")),
            );
        }
    }
    r
}
