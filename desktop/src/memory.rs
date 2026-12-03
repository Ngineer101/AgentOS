//! Workspace memory (protocol 19): short facts about a project, each with why it holds, that
//! every agent session in the workspace starts with and can search and save. The screen lists
//! the workspaces beside the chosen one's memories, with the suggestions its sessions left
//! waiting above them. A session's first message says how many memories it was given, and an
//! agent's save can be undone from its tool card.

use crate::automations::{pick_menu, picker, Opt};
use crate::bridge::Tag;
use crate::icons as ic;
use crate::look::{Btn, Theme, MEDIUM};
use crate::model::{App, Screen, ToastAction, ToastKind};
use crate::settings::footnote;
use crate::sheet::scrim;
use crate::view::{clip, now_ms, when_label};
use agenthost_proto::jsonrpc::RpcError;
use agenthost_proto::methods as m;
use agenthost_proto::*;
use rune::{col, el, icon, row, text, Color, El, ScrollSpec, TextEdit, TextStyle, Tx};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const KIND_PICKER: &str = "mem-kind";

/// What a memory reply is for.
#[derive(Debug, Clone, PartialEq)]
pub enum MemTag {
    /// The `gen`-th `memory.list` for the screen: only the latest answer is shown.
    List(u64),
    /// `memory.list` of this workspace's live memories: what suggestions would replace.
    Live(String),
    /// `memory.proposals` of this workspace.
    Proposals(String),
    /// `memory.create`, `memory.update` or `memory.retire`: answered with the memory.
    Saved { what: String },
    /// `memory.delete` from the screen.
    Deleted,
    /// `memory.delete` as the Undo of an agent's save of this memory.
    Undo(String),
    /// `memory.resolve` of this suggestion in this workspace.
    Resolved { proposal_id: String, workspace_id: String },
}

/// What the editor is writing.
#[derive(Debug, Clone, PartialEq)]
pub enum Editing {
    /// A memory typed in by hand.
    New,
    Memory(String),
    /// A suggestion, accepted with the edits.
    Proposal(String),
}

/// The Memory screen's state, and what the rest of the app knows of memories.
#[derive(Default)]
pub struct Mem {
    /// The workspace the screen shows.
    pub ws: Option<String>,
    /// Its memories as last listed (for the search and the filter below).
    pub list: Vec<Memory>,
    pub loaded: bool,
    pub list_error: Option<String>,
    /// Counts `memory.list` calls, so a late answer for an older search is dropped.
    pub gen: u64,
    pub search: TextEdit,
    pub search_due: Option<std::time::Instant>,
    /// Replaced and retired memories are listed too.
    pub include_old: bool,
    /// Open suggestions, by workspace.
    pub proposals: HashMap<String, Vec<MemoryProposal>>,
    /// Workspaces whose suggestions were asked for since connecting.
    asked: HashSet<String>,
    /// Suggestions already seen: newer ones get a toast.
    seen: HashSet<String>,
    /// Memories by id, as last heard of: what a suggestion replaces or retires.
    pub known: HashMap<String, Memory>,
    /// Suggestions being accepted or rejected.
    pub resolving: HashSet<String>,
    pub editing: Option<Editing>,
    pub edit_text: TextEdit,
    pub edit_why: TextEdit,
    pub edit_kind: MemoryKind,
    pub confirm_delete: Option<String>,
    /// Agent saves being undone, and undone ones.
    pub undoing: HashSet<String>,
    pub undone: HashSet<String>,
    /// Memories deleted while this app watched.
    pub gone: HashSet<String>,
    /// The calls made while there is no bridge (tests).
    pub calls: Vec<(&'static str, Value)>,
}

impl Mem {
    /// Everything from the host goes (on a disconnect); the workspace shown stays.
    pub fn reset(&mut self) {
        let ws = self.ws.take();
        *self = Mem { ws, ..Default::default() };
    }

    pub fn open_count(&self) -> usize {
        self.proposals.values().map(Vec::len).sum()
    }
}

pub fn kind_name(k: MemoryKind) -> &'static str {
    match k {
        MemoryKind::Decision => "Decision",
        MemoryKind::Convention => "Convention",
        MemoryKind::Gotcha => "Gotcha",
        MemoryKind::Fact => "Fact",
    }
}

fn agent_name(a: Option<&str>) -> Option<String> {
    let a = a?;
    Some(AgentKind::parse(a).map(|k| k.display_name().to_string()).unwrap_or_else(|| a.to_string()))
}

/// Where a memory came from: "Claude Code", "You" or "Suggested".
pub fn source_label(m: &Memory) -> String {
    match m.source {
        MemorySource::Agent => agent_name(m.agent.as_deref()).unwrap_or_else(|| "An agent".into()),
        MemorySource::Proposal => "Suggested".into(),
        MemorySource::User => "You".into(),
    }
}

/// The chip on a session's first message: "Workspace memory · 14 of 20", or "· 14" when it
/// got them all.
pub fn chip_text(u: MemoryUsed) -> String {
    if u.included == u.total {
        format!("Workspace memory · {}", u.included)
    } else {
        format!("Workspace memory · {} of {}", u.included, u.total)
    }
}

/// What a session started with: the message its first turn began with (by seq), and how many
/// memories that turn was given. None when it got none.
pub fn used_at(events: &[Event]) -> Option<(i64, MemoryUsed)> {
    let e = events.iter().find(|e| e.kind == EventType::SessionState && e.payload["state"] == "running" && e.payload["memory"].is_object())?;
    let used: MemoryUsed = serde_json::from_value(e.payload["memory"].clone()).ok()?;
    let seq = e.payload["prompt_seq"].as_i64().or_else(|| events.iter().find(|p| p.kind == EventType::Prompt).map(|p| p.seq))?;
    Some((seq, used))
}

/// A completed `agenthost__memory_save` call: the memory it saved.
pub fn saved_memory(call: &Value, result: Option<&Event>) -> Option<String> {
    if call["name"] != "memory_save" || call["connector_id"] != BUILTIN_CONNECTOR_ID {
        return None;
    }
    let r = &result?.payload;
    if r["status"] != "completed" {
        return None;
    }
    r["memory_id"].as_str().map(str::to_string)
}

/// An agent's memory save: its card stays in view rather than folding into the steps, so its
/// Undo does.
pub fn is_save_call(e: &Event) -> bool {
    e.kind == EventType::ToolCall && e.payload["name"] == "memory_save" && e.payload["connector_id"] == BUILTIN_CONNECTOR_ID
}

impl App {
    /// The host has workspace memory (protocol 19).
    pub fn host_has_memory(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.protocol_version >= 19)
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
            .or_else(|| self.workspaces.iter().find(|w| self.mem.proposals.get(&w.workspace_id).is_some_and(|p| !p.is_empty())).map(|w| w.workspace_id.clone()))
            .or_else(|| self.workspaces.iter().find(|w| w.kind != WorkspaceKind::Scratch).map(|w| w.workspace_id.clone()))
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
                if let Some(ws) = self.mem.ws.clone() {
                    self.memory_fetch_proposals(&ws);
                }
            }
        }
    }

    /// Show another workspace's memory.
    pub fn pick_memory_ws(&mut self, ws: &str) {
        self.menu = None;
        if self.mem.ws.as_deref() != Some(ws) {
            self.mem.editing = None;
            self.mem.list.clear();
            self.mem.loaded = false;
            self.mem.list_error = None;
        }
        self.mem.ws = Some(ws.to_string());
        self.memory_refresh();
        self.memory_fetch_proposals(ws);
    }

    /// List the shown workspace's memories again, for the search and filter as they are.
    pub fn memory_refresh(&mut self) {
        let Some(ws) = self.mem.ws.clone() else { return };
        self.mem.search_due = None;
        self.mem.gen += 1;
        let mut p = json!({"workspace_id": ws});
        let q = self.mem.search.text.trim();
        if !q.is_empty() {
            p["query"] = json!(q);
        }
        if self.mem.include_old {
            p["include_old"] = json!(true);
        }
        self.mem_call(MemTag::List(self.mem.gen), m::MEMORY_LIST, p);
    }

    /// The search field changed: search once typing pauses.
    pub fn memory_search_edited(&mut self, now: std::time::Instant) {
        self.mem.search_due = Some(now + crate::model::SEARCH_DEBOUNCE);
    }

    /// Run the search if it's due. The time left otherwise, for the next wake.
    pub fn memory_search_if_due(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        let due = self.mem.search_due?;
        if now < due {
            return Some(due - now);
        }
        self.memory_refresh();
        None
    }

    pub fn set_memory_include_old(&mut self, on: bool) {
        self.mem.include_old = on;
        self.memory_refresh();
    }

    /// Ask for a workspace's open suggestions.
    pub fn memory_fetch_proposals(&mut self, ws: &str) {
        self.mem.asked.insert(ws.to_string());
        self.mem_call(MemTag::Proposals(ws.to_string()), m::MEMORY_PROPOSALS, json!({"workspace_id": ws}));
    }

    /// Every workspace's suggestions not asked for yet, for the sidebar's count.
    pub fn memory_fetch_all_proposals(&mut self) {
        if !self.host_has_memory() {
            return;
        }
        let ids: Vec<String> = self.workspaces.iter().map(|w| w.workspace_id.clone()).filter(|id| !self.mem.asked.contains(id)).collect();
        for id in ids {
            self.memory_fetch_proposals(&id);
        }
    }

    fn upsert_memory(&mut self, mem: Memory) {
        if self.mem.ws.as_deref() == Some(mem.workspace_id.as_str()) {
            match self.mem.list.iter_mut().find(|x| x.memory_id == mem.memory_id) {
                Some(x) => *x = mem.clone(),
                None => self.mem.list.insert(0, mem.clone()),
            }
        }
        self.mem.known.insert(mem.memory_id.clone(), mem);
    }

    /// Pin a memory (always given to new sessions), or unpin it.
    pub fn set_memory_pinned(&mut self, id: &str, pinned: bool) {
        if let Some(x) = self.mem.list.iter_mut().find(|x| x.memory_id == id) {
            x.pinned = pinned;
        }
        let what = if pinned { "Pin memory" } else { "Unpin memory" };
        self.mem_call(MemTag::Saved { what: what.into() }, m::MEMORY_UPDATE, json!({"memory_id": id, "pinned": pinned}));
    }

    /// Retire a memory (no longer true), or bring it back.
    pub fn set_memory_retired(&mut self, id: &str, retired: bool) {
        if let Some(x) = self.mem.list.iter_mut().find(|x| x.memory_id == id) {
            x.retired_at = if retired { Some(now_ms()) } else { None };
        }
        let what = if retired { "Retire memory" } else { "Bring the memory back" };
        self.mem_call(MemTag::Saved { what: what.into() }, m::MEMORY_RETIRE, json!({"memory_id": id, "retired": retired}));
    }

    fn start_edit(&mut self, what: Editing, text: &str, why: &str, kind: MemoryKind) {
        self.menu = None;
        self.mem.editing = Some(what);
        self.mem.edit_text = TextEdit::new(text);
        self.mem.edit_text.focused = true;
        self.mem.edit_why = TextEdit::new(why);
        self.mem.edit_kind = kind;
    }

    /// Write a memory by hand.
    pub fn new_memory(&mut self) {
        self.start_edit(Editing::New, "", "", MemoryKind::Fact);
    }

    /// Edit a memory in place.
    pub fn edit_memory(&mut self, id: &str) {
        let Some(x) = self.mem.list.iter().find(|x| x.memory_id == id).cloned() else { return };
        self.start_edit(Editing::Memory(id.to_string()), &x.text, &x.why, x.kind);
    }

    /// Edit a suggestion before accepting it.
    pub fn edit_proposal(&mut self, id: &str) {
        let Some(p) = self.mem.proposals.values().flatten().find(|p| p.proposal_id == id).cloned() else { return };
        self.start_edit(Editing::Proposal(id.to_string()), &p.text, &p.why, p.kind);
    }

    pub fn cancel_memory_edit(&mut self) {
        self.mem.editing = None;
        self.menu = None;
    }

    pub fn pick_memory_kind(&mut self, id: &str) {
        self.menu = None;
        if let Some(k) = MemoryKind::parse(id) {
            self.mem.edit_kind = k;
        }
    }

    /// The editor has a fact to save.
    pub fn memory_edit_ready(&self) -> bool {
        self.mem.editing.is_some() && !self.mem.edit_text.text.trim().is_empty()
    }

    /// Save what the editor holds: a new memory, an edit, or a suggestion with its edits.
    pub fn save_memory_edit(&mut self) {
        if !self.memory_edit_ready() {
            return;
        }
        let Some(what) = self.mem.editing.take() else { return };
        let text = self.mem.edit_text.text.trim().to_string();
        let why = self.mem.edit_why.text.trim().to_string();
        let kind = self.mem.edit_kind;
        match what {
            Editing::New => {
                let Some(ws) = self.mem.ws.clone() else { return };
                self.mem_call(MemTag::Saved { what: "Add memory".into() }, m::MEMORY_CREATE, json!({"workspace_id": ws, "text": text, "why": why, "kind": kind}));
            }
            Editing::Memory(id) => {
                if let Some(x) = self.mem.list.iter_mut().find(|x| x.memory_id == id) {
                    (x.text, x.why, x.kind) = (text.clone(), why.clone(), kind);
                }
                self.mem_call(MemTag::Saved { what: "Save memory".into() }, m::MEMORY_UPDATE, json!({"memory_id": id, "text": text, "why": why, "kind": kind}));
            }
            Editing::Proposal(id) => self.resolve_proposal_with(&id, true, Some((text, why, kind))),
        }
    }

    /// Accept or reject a suggestion as it stands.
    pub fn resolve_proposal(&mut self, id: &str, accept: bool) {
        self.resolve_proposal_with(id, accept, None);
    }

    fn resolve_proposal_with(&mut self, id: &str, accept: bool, edits: Option<(String, String, MemoryKind)>) {
        let Some(ws) = self.mem.proposals.iter().find(|(_, l)| l.iter().any(|p| p.proposal_id == id)).map(|(w, _)| w.clone()) else { return };
        if !self.mem.resolving.insert(id.to_string()) {
            return;
        }
        if self.mem.editing == Some(Editing::Proposal(id.to_string())) {
            self.mem.editing = None;
        }
        let mut p = json!({"proposal_id": id, "accept": accept});
        if let Some((text, why, kind)) = edits {
            p["text"] = json!(text);
            p["why"] = json!(why);
            p["kind"] = json!(kind);
        }
        self.mem_call(MemTag::Resolved { proposal_id: id.to_string(), workspace_id: ws }, m::MEMORY_RESOLVE, p);
    }

    /// Delete…: asks first, then deletes for good.
    pub fn delete_memory(&mut self, id: &str) {
        if self.mem.confirm_delete.as_deref() != Some(id) {
            self.menu = None;
            self.mem.confirm_delete = Some(id.to_string());
            return;
        }
        self.mem.confirm_delete = None;
        self.mem.list.retain(|x| x.memory_id != id);
        if self.mem.editing == Some(Editing::Memory(id.to_string())) {
            self.mem.editing = None;
        }
        self.mem_call(MemTag::Deleted, m::MEMORY_DELETE, json!({"memory_id": id}));
    }

    /// Undo an agent's save: the memory goes, and what it replaced comes back.
    pub fn undo_memory_save(&mut self, id: &str) {
        if self.mem.undone.contains(id) || !self.mem.undoing.insert(id.to_string()) {
            return;
        }
        self.mem_call(MemTag::Undo(id.to_string()), m::MEMORY_DELETE, json!({"memory_id": id}));
    }

    pub(crate) fn memory_reply(&mut self, tag: MemTag, result: Result<Value, RpcError>) {
        let parse_list = |v: Value| serde_json::from_value::<Vec<Memory>>(v).unwrap_or_default();
        match (tag, result) {
            (MemTag::List(gen), r) if gen == self.mem.gen => {
                self.mem.loaded = true;
                match r {
                    Ok(v) => {
                        self.mem.list = parse_list(v);
                        self.mem.list_error = None;
                        for x in &self.mem.list {
                            self.mem.known.insert(x.memory_id.clone(), x.clone());
                        }
                    }
                    Err(e) => {
                        self.mem.list.clear();
                        self.mem.list_error = Some(e.message);
                    }
                }
            }
            (MemTag::List(_), _) => {}
            (MemTag::Live(_), Ok(v)) => {
                for x in parse_list(v) {
                    self.mem.known.insert(x.memory_id.clone(), x);
                }
            }
            (MemTag::Live(_), Err(_)) => {}
            (MemTag::Proposals(ws), Ok(v)) => {
                let list: Vec<MemoryProposal> = serde_json::from_value(v).unwrap_or_default();
                self.memory_proposals_arrived(&ws, list);
            }
            // An older host: no suggestions.
            (MemTag::Proposals(ws), Err(_)) => {
                self.mem.proposals.remove(&ws);
            }
            (MemTag::Saved { .. }, Ok(v)) => {
                if let Ok(x) = serde_json::from_value::<Memory>(v) {
                    self.upsert_memory(x);
                }
            }
            (MemTag::Saved { what }, Err(e)) => {
                self.error = Some(format!("{what} failed: {}", e.message));
                self.memory_refresh();
            }
            (MemTag::Deleted, Ok(_)) => {}
            (MemTag::Deleted, Err(e)) => {
                self.error = Some(format!("Delete memory failed: {}", e.message));
                self.memory_refresh();
            }
            (MemTag::Undo(id), Ok(_)) => {
                self.mem.undoing.remove(&id);
                self.mem.undone.insert(id);
            }
            (MemTag::Undo(id), Err(e)) => {
                self.mem.undoing.remove(&id);
                self.error = Some(format!("Could not undo the save: {}", e.message));
            }
            (MemTag::Resolved { proposal_id, workspace_id }, Ok(v)) => {
                self.mem.resolving.remove(&proposal_id);
                if let Some(l) = self.mem.proposals.get_mut(&workspace_id) {
                    l.retain(|p| p.proposal_id != proposal_id);
                }
                if let Ok(x) = serde_json::from_value::<Memory>(v) {
                    self.upsert_memory(x);
                }
                if self.mem.ws.as_deref() == Some(workspace_id.as_str()) {
                    self.memory_refresh();
                }
            }
            (MemTag::Resolved { proposal_id, workspace_id }, Err(e)) => {
                self.mem.resolving.remove(&proposal_id);
                self.error = Some(format!("Could not resolve the suggestion: {}", e.message));
                self.memory_fetch_proposals(&workspace_id);
            }
        }
    }

    /// A workspace's open suggestions: new ones get a toast, unless they're on screen.
    fn memory_proposals_arrived(&mut self, ws: &str, list: Vec<MemoryProposal>) {
        let first = !self.mem.proposals.contains_key(ws);
        let before: HashSet<&str> = self.mem.proposals.get(ws).into_iter().flatten().map(|p| p.proposal_id.as_str()).collect();
        let fresh = list.iter().filter(|p| !self.mem.seen.contains(&p.proposal_id) && !before.contains(p.proposal_id.as_str())).count();
        self.mem.seen.extend(list.iter().map(|p| p.proposal_id.clone()));
        // What they would replace or retire, to show beside them.
        let targets = list.iter().any(|p| p.target_memory_id.as_ref().is_some_and(|t| !self.mem.known.contains_key(t)));
        self.mem.proposals.insert(ws.to_string(), list);
        if targets {
            self.mem_call(MemTag::Live(ws.to_string()), m::MEMORY_LIST, json!({"workspace_id": ws}));
        }
        let shown = self.screen == Screen::Memory && self.mem.ws.as_deref() == Some(ws);
        if !first && fresh > 0 && !shown {
            let name = self.workspace(ws).map(|w| if w.kind == WorkspaceKind::Scratch { "Quick tasks".to_string() } else { w.name.clone() }).unwrap_or_else(|| "a workspace".into());
            let what = if fresh == 1 { "A memory suggestion".to_string() } else { format!("{fresh} memory suggestions") };
            self.push_toast(ToastKind::Info, format!("{what} for {name}: review them in Memory."), Some(ToastAction::ShowMemory(ws.to_string())), std::time::Instant::now());
        }
    }

    pub(crate) fn on_memory_changed(&mut self, ch: MemoryChanged) {
        if let Some(x) = &ch.memory {
            self.mem.known.insert(x.memory_id.clone(), x.clone());
        }
        if ch.removed {
            if let Some(id) = &ch.memory_id {
                self.mem.known.remove(id);
                self.mem.gone.insert(id.clone());
                if self.mem.confirm_delete.as_deref() == Some(id.as_str()) {
                    self.mem.confirm_delete = None;
                }
            }
        }
        let here = self.mem.ws.as_deref() == Some(ch.workspace_id.as_str());
        if here && self.screen == Screen::Memory && (ch.memory.is_some() || ch.memory_id.is_some()) {
            self.memory_refresh();
        }
        if ch.proposals_changed {
            self.memory_fetch_proposals(&ch.workspace_id);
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

/// The toolbar's subtitle on this screen.
pub fn summary(s: &App) -> String {
    let Some(ws) = s.mem.ws.as_deref() else { return String::new() };
    let live = s.mem.list.iter().filter(|x| x.is_live()).count();
    let mut parts = vec![format!("{} · {live} memor{}", ws_name(s, ws), if live == 1 { "y" } else { "ies" })];
    let open = s.mem.proposals.get(ws).map(Vec::len).unwrap_or(0);
    if open > 0 {
        parts.push(format!("{open} suggestion{}", if open == 1 { "" } else { "s" }));
    }
    parts.join(" · ")
}

/// A count that wants you: suggestions waiting.
pub fn badge(t: &Theme, n: usize) -> El {
    row().h(16.0).min_w(16.0).px(5.0).center().radius(8.0).fill(t.accent).child(text(n.to_string()).font(TextStyle::new(11.0, MEDIUM)).color(Color::WHITE))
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
            .child(t.small("This host has no workspace memory. Update agenthostd to keep decisions and conventions every session can use.").wrap_anywhere().align(rune::Align::Center).max_w(420.0));
    }
    let mac = t.mac();
    let head = row().w_full().h(if mac { 40.0 } else { 46.0 }).px(if mac { 16.0 } else { 14.0 }).gap(8.0).center_y().child(t.section_title("Workspaces"));
    let mut list = col().key("memory-ws-list").w_full().px(if mac { 10.0 } else { 6.0 }).pb(8.0).gap(if mac { 2.0 } else { 4.0 }).role("list").focus_group();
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
    left = if mac { left.fill(Color::WHITE.alpha(0.02)).border_sides([0.0, 0.5, 0.0, 0.0], t.sep) } else { left.border_sides([0.0, 1.0, 0.0, 0.0], Color::BLACK.alpha(0.35)) };
    let detail = col()
        .key("memory-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(row().w_full().px(24.0).pt(20.0).pb(28.0).justify_center().child(detail(s, t).w_full().max_w(t.column)));
    let mut screen = row().key("memory").w_full().grow(1.0).min_h(0.0).child(left).child(detail);
    if let Some(m) = pick_menu(s, t, KIND_PICKER, kind_options(s), App::pick_memory_kind) {
        screen = screen.child(m);
    }
    screen
}

fn ws_row(s: &App, t: &Theme, w: &Workspace) -> El {
    let mac = t.mac();
    let id = w.workspace_id.clone();
    let selected = s.mem.ws.as_deref() == Some(id.as_str());
    let name = ws_name(s, &id);
    let open = s.mem.proposals.get(&id).map(Vec::len).unwrap_or(0);
    let label = if open > 0 { format!("{name}, {open} suggestion{}", if open == 1 { "" } else { "s" }) } else { name.clone() };
    let mut r = row()
        .key(format!("memory-ws-{id}"))
        .w_full()
        .gap(if mac { 9.0 } else { 10.0 })
        .px(if mac { 10.0 } else { 12.0 })
        .py(if mac { 7.0 } else { 9.0 })
        .center_y()
        .radius(t.row_radius)
        .role("listitem")
        .label(label)
        .focusable(true)
        .on_press(move |s: &mut App| s.pick_memory_ws(&id))
        .child(row().size(16.0, 16.0).center().child(icon(&ic::FOLDER, 13.0).color(t.text2)))
        .child(text(name).font(TextStyle { weight: if selected && !mac { MEDIUM } else { 400.0 }, ..t.font() }).color(t.text).truncate().grow(1.0).min_w(0.0));
    if !w.memory.enabled {
        r = r.child(t.faint("Off"));
    }
    if open > 0 {
        r = r.child(badge(t, open));
    }
    if selected {
        r.fill(if mac { t.accent.alpha(0.22) } else { t.row_selected })
    } else {
        r.hover(t.row_hover)
    }
}

fn kind_options(s: &App) -> Vec<Opt> {
    MemoryKind::ALL.into_iter().map(|k| Opt { id: k.as_str().into(), title: kind_name(k).into(), checked: s.mem.edit_kind == k, enabled: true }).collect()
}

/// The chosen workspace: its suggestions, the search, and its memories.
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
            .child(t.small("Add a workspace to keep a memory of it.").wrap_anywhere().align(rune::Align::Center).max_w(420.0));
    };
    let mut c = col().key("memory-ws").w_full().gap(if mac { 10.0 } else { 12.0 });
    c = c.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text(ws_name(s, &ws)).font(TextStyle::new(15.0, MEDIUM)).color(t.text).truncate().grow(1.0).min_w(0.0))
            .child(t.icon_button(&ic::PLUS, if mac { 14.0 } else { 16.0 }, "New Memory", |s: &mut App, _: &mut Tx| s.new_memory()).key("new-memory")),
    );
    if s.workspace(&ws).is_some_and(|w| !w.memory.enabled) {
        c = c.child(t.small("Memory is off here: new sessions don't get these, and agents can't search or save them. Turn it on in the workspace's settings.").wrap_anywhere().key("memory-off"));
    }
    let proposals = s.mem.proposals.get(&ws).map(Vec::as_slice).unwrap_or_default();
    if !proposals.is_empty() {
        let rows = proposals.iter().map(|p| proposal_row(s, t, p)).collect();
        c = c
            .child(el().h(4.0))
            .child(row().gap(8.0).center_y().child(t.group_title("Suggestions")).child(badge(t, proposals.len())))
            .child(t.group(rows, 0.0).key("memory-proposals"))
            .child(footnote(t, "Left by sessions when they ended. Nothing changes until you accept one."));
    }
    let on = s.mem.include_old;
    // With nothing to search or filter yet, the screen is only its empty state, centred.
    let bare = s.mem.loaded && !on && s.mem.search.text.trim().is_empty() && s.mem.list_error.is_none() && s.mem.editing != Some(Editing::New) && !s.mem.list.iter().any(|x| x.workspace_id == ws);
    if bare {
        return c.child(empty(t));
    }
    c = c.child(el().h(4.0)).child(search_field(s, t));
    c = c.child(row().key("memory-old").w_full().gap(8.0).center_y().child(t.checkbox(on, "Show replaced and retired", move |s: &mut App| s.set_memory_include_old(!on)).key("memory-old-box")).child(t.small("Show replaced and retired")));
    let mut rows = vec![];
    if s.mem.editing == Some(Editing::New) {
        rows.push(editor(s, t, "Add").key("memory-new"));
    }
    let shown: Vec<&Memory> = s.mem.list.iter().filter(|x| x.workspace_id == ws && (on || x.is_live())).collect();
    let now = now_ms();
    for x in &shown {
        if s.mem.editing == Some(Editing::Memory(x.memory_id.clone())) {
            rows.push(editor(s, t, "Save").key(format!("memory-{}", x.memory_id)));
        } else {
            rows.push(memory_row(s, t, x, now));
        }
    }
    let q = s.mem.search.text.trim();
    if let Some(e) = &s.mem.list_error {
        c = c.child(t.small(format!("Could not list the memories: {e}")).color(t.danger).wrap_anywhere());
    } else if shown.is_empty() && s.mem.editing != Some(Editing::New) {
        if !q.is_empty() {
            c = c.child(t.small(format!("No memories match \u{201c}{}\u{201d}.", clip(q, 60))).wrap_anywhere().key("memory-no-match"));
        } else if s.mem.loaded {
            c = c.child(empty(t));
        }
    }
    if !rows.is_empty() {
        c = c.child(t.group(rows, 0.0).key("memory-list"));
    }
    c.child(footnote(t, "Every agent in this workspace starts with the most relevant of these, and can search and save them. Pinned ones are always included. They stay on this computer, not in the repository."))
}

fn empty(t: &Theme) -> El {
    col()
        .key("memory-empty")
        .w_full()
        .pt(40.0)
        .center()
        .gap(10.0)
        .child(icon(&ic::MEMORY, 40.0).color(t.text3))
        .child(text("No Memories Yet").font(TextStyle::new(15.0, MEDIUM)).color(t.text))
        .child(
            t.small("What this project's sessions learn, for every agent to start with.")
                .wrap_anywhere()
                .align(rune::Align::Center)
                .max_w(360.0),
        )
        .child(row().pt(6.0).child(t.button("New Memory", Btn::Primary, None, |s| s.new_memory()).key("empty-new-memory")))
}

fn search_field(s: &App, t: &Theme) -> El {
    let mac = t.mac();
    let input = rune::text_input(&s.mem.search, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.3).round()))
        .single_line()
        .key("memory-search-field")
        .label("Search memories")
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Search memories", t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(|s: &mut App| &mut s.mem.search)
        .on_input_change(|s: &mut App, tx: &mut Tx| {
            s.memory_search_edited(std::time::Instant::now());
            tx.wake_after(crate::model::SEARCH_DEBOUNCE);
        })
        // Return searches now.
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
        field = field.child(row().key("memory-search-clear").role("button").label("Clear search").help("Clear search").on_press(|s: &mut App| {
            s.mem.search.replace_text("");
            s.memory_refresh();
        }).child(icon(&ic::XMARK_CIRCLE, 13.0).color(t.text3)));
    }
    if s.mem.search.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }
    field
}

fn pad(t: &Theme, e: El) -> El {
    e.w_full().px(if t.mac() { 12.0 } else { 14.0 }).py(if t.mac() { 10.0 } else { 12.0 })
}

fn memory_row(s: &App, t: &Theme, x: &Memory, now: i64) -> El {
    let mac = t.mac();
    let id = &x.memory_id;
    let size = if mac { 14.0 } else { 16.0 };
    let mut top = row().w_full().gap(6.0).center_y().child(text(kind_name(x.kind)).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.text3));
    if x.pinned {
        top = top.child(icon(&ic::PIN, 11.0).color(t.accent_text)).child(text("Pinned").font(TextStyle::new(t.fs_small, 400.0)).color(t.accent_text));
    }
    if x.superseded_by.is_some() {
        top = top.child(t.faint("· Replaced"));
    } else if x.retired_at.is_some() {
        top = top.child(t.faint("· Retired"));
    }
    top = top.child(el().grow(1.0));
    let (ip, pinned) = (id.clone(), x.pinned);
    top = top.child(t.icon_button(if pinned { &ic::UNPIN } else { &ic::PIN }, size, if pinned { "Unpin" } else { "Pin: always give it to new sessions" }, move |s: &mut App, _: &mut Tx| s.set_memory_pinned(&ip, !pinned)).key(format!("memory-pin-{id}")));
    let ie = id.clone();
    top = top.child(t.icon_button(&ic::COMPOSE, size, "Edit", move |s: &mut App, _: &mut Tx| s.edit_memory(&ie)).key(format!("memory-edit-{id}")));
    if x.superseded_by.is_none() {
        let (ir, retired) = (id.clone(), x.retired_at.is_some());
        top = top.child(t.icon_button(if retired { &ic::REOPEN } else { &ic::ARCHIVE }, size, if retired { "Bring Back" } else { "Retire: no longer true" }, move |s: &mut App, _: &mut Tx| s.set_memory_retired(&ir, !retired)).key(format!("memory-retire-{id}")));
    }
    let idd = id.clone();
    top = top.child(t.icon_button_tinted(&ic::TRASH, size, "Delete…", t.danger, move |s: &mut App, _: &mut Tx| s.delete_memory(&idd)).key(format!("memory-delete-{id}")));
    let ink = if x.is_live() { t.text } else { t.text2 };
    let mut c = col().key(format!("memory-{id}")).role("listitem").label(x.text.clone()).gap(3.0).child(top).child(text(x.text.clone()).font(t.font()).color(ink).wrap_anywhere().selectable(true));
    if !x.why.is_empty() {
        c = c.child(t.small(x.why.clone()).wrap_anywhere().selectable(true));
    }
    let mut meta = format!("{} · {}", source_label(x), when_label(x.created_at, now, s.look));
    if let Some(title) = x.session_id.as_deref().and_then(|sid| s.session(sid)).map(|sess| s.session_title(sess)) {
        meta = format!("{meta} · {}", clip(&title, 60));
    }
    pad(t, c.child(t.faint(meta).truncate().pt(2.0)))
}

/// What a suggestion would do: add a memory, replace one, or retire one.
fn action_label(a: ProposalAction) -> &'static str {
    match a {
        ProposalAction::Add => "Add",
        ProposalAction::Supersede => "Replace",
        ProposalAction::Retire => "Retire",
    }
}

fn proposal_row(s: &App, t: &Theme, p: &MemoryProposal) -> El {
    let id = &p.proposal_id;
    if s.mem.editing == Some(Editing::Proposal(id.clone())) {
        return editor(s, t, "Accept").key(format!("proposal-{id}"));
    }
    let busy = s.mem.resolving.contains(id);
    let mut top = row().w_full().gap(6.0).center_y().child(text(action_label(p.action)).font(TextStyle::new(t.fs_small, MEDIUM)).color(t.accent_text));
    if p.action != ProposalAction::Retire {
        top = top.child(t.faint(format!("· {}", kind_name(p.kind))));
    }
    top = top.child(el().grow(1.0));
    let title = p.session_title.clone().unwrap_or_else(|| "a session".into());
    let from = format!("From \u{201c}{}\u{201d}", clip(&title, 60));
    match s.session(&p.session_id) {
        Some(_) => {
            let sid = p.session_id.clone();
            top = top.child(
                text(from.clone())
                    .font(t.font_small())
                    .color(t.accent_text)
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .key(format!("proposal-session-{id}"))
                    .role("link")
                    .label(format!("Open {title}"))
                    .focusable(true)
                    .on_press(move |s: &mut App| s.open_session(&sid)),
            )
        }
        None => top = top.child(t.faint(from).truncate().shrink().min_w(0.0)),
    }
    let mut c = col().key(format!("proposal-{id}")).role("listitem").label(format!("{} suggestion: {}", action_label(p.action), p.text)).gap(3.0).child(top);
    let target = p.target_memory_id.as_deref().map(|tid| s.mem.known.get(tid).map(|m| m.text.clone()).unwrap_or_else(|| "A memory that's no longer listed".into()));
    match p.action {
        ProposalAction::Add => c = c.child(text(p.text.clone()).font(t.font()).color(t.text).wrap_anywhere().selectable(true)),
        ProposalAction::Supersede => {
            if let Some(old) = target {
                c = c.child(t.small(format!("Replaces: {old}")).wrap_anywhere().key(format!("proposal-target-{id}")));
            }
            c = c.child(text(p.text.clone()).font(t.font()).color(t.text).wrap_anywhere().selectable(true));
        }
        // The memory it would retire, then why.
        ProposalAction::Retire => {
            if let Some(old) = target {
                c = c.child(text(old).font(t.font()).color(t.text).wrap_anywhere().selectable(true).key(format!("proposal-target-{id}")));
            }
            if !p.text.is_empty() {
                c = c.child(t.small(format!("No longer true: {}", p.text)).wrap_anywhere());
            }
        }
    }
    if !p.why.is_empty() {
        c = c.child(t.small(p.why.clone()).wrap_anywhere().selectable(true));
    }
    let (ia, ie, ir) = (id.clone(), id.clone(), id.clone());
    let mut buttons = row().w_full().gap(8.0).pt(6.0).center_y();
    if busy {
        buttons = buttons.child(t.faint("Saving…"));
    } else {
        buttons = buttons.child(t.icon_action_tinted(&ic::CHECK, "Accept", t.ok, move |s: &mut App, _: &mut Tx| s.resolve_proposal(&ia, true)).key(format!("proposal-accept-{id}")));
        if p.action != ProposalAction::Retire {
            buttons = buttons.child(t.icon_act(&ic::PENCIL, "Edit before accepting", move |s| s.edit_proposal(&ie)).key(format!("proposal-edit-{id}")));
        }
        buttons = buttons.child(t.icon_act(&ic::CROSS, "Reject", move |s| s.resolve_proposal(&ir, false)).key(format!("proposal-reject-{id}")));
    }
    pad(t, c.child(buttons))
}

/// A box for the editor's text: Return saves.
fn area(t: &Theme, edit: &TextEdit, key: &str, label: &str, placeholder: &str, access: fn(&mut App) -> &mut TextEdit) -> El {
    let mac = t.mac();
    let input = rune::text_input(edit, TextStyle::new(t.fs, 400.0).lh((t.fs * 1.4).round()))
        .key(key.to_string())
        .wrap_anywhere()
        .label(label.to_string())
        .w_full()
        .color(t.text)
        .placeholder(placeholder.to_string(), t.text3)
        .caret(t.text, t.accent.alpha(0.35))
        .on_edit(access)
        .on_submit(|s: &mut App, _: &mut Tx| s.save_memory_edit());
    let mut field = row().role("textbox").w_full().px(if mac { 8.0 } else { 10.0 }).py(if mac { 6.0 } else { 8.0 }).items_start().radius(t.box_radius).fill(t.field).child(rune::auto_grow(input, 1, 8));
    if mac {
        field = field.border(0.5, t.field_border);
    }
    if edit.focused {
        field = field.box_shadow(rune::Shadow { spread: 3.0, color: t.focus, ..Default::default() });
    }
    field
}

/// The editor in place of a memory or suggestion (or at the top, for a new one): the fact,
/// why, its kind, then Cancel and `save`.
fn editor(s: &App, t: &Theme, save: &str) -> El {
    let ready = s.memory_edit_ready();
    let kind = row().gap(8.0).center_y().child(t.small("Kind")).child(picker(t, KIND_PICKER, kind_name(s.mem.edit_kind), kind_options(s), App::pick_memory_kind));
    let buttons = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(kind)
        .child(el().grow(1.0))
        .child(t.button("Cancel", Btn::Default, None, |s| s.cancel_memory_edit()).key("memory-edit-cancel"))
        .child(t.button(save, if ready { Btn::Primary } else { Btn::Default }, None, |s| s.save_memory_edit()).key("memory-edit-save").disabled(!ready).opacity(if ready { 1.0 } else { 0.5 }));
    let c = col()
        .key("memory-editor")
        .gap(8.0)
        .child(area(t, &s.mem.edit_text, "memory-edit-text", "Memory", "The fact: a decision, a convention, or a trap to avoid", |s: &mut App| &mut s.mem.edit_text))
        .child(area(t, &s.mem.edit_why, "memory-edit-why", "Why", "Why it holds (optional)", |s: &mut App| &mut s.mem.edit_why))
        .child(buttons);
    col().w_full().child(pad(t, c))
}

/// Delete… asks first.
pub fn confirm(s: &App, t: &Theme) -> Option<El> {
    let id = s.mem.confirm_delete.clone()?;
    let mac = t.mac();
    let what = s.mem.list.iter().find(|x| x.memory_id == id).map(|x| clip(&x.text, 60)).unwrap_or_default();
    let title = format!("Delete \u{201c}{what}\u{201d}?");
    let cancel = |s: &mut App| s.mem.confirm_delete = None;
    let go = t.button("Delete", Btn::Destructive, None, move |s| s.delete_memory(&id)).key("confirm-delete-memory").default_button();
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
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.35)).shadow(24.0, 64.0, Color::BLACK.alpha(0.55)).box_shadow(rune::Shadow { y: 1.0, color: Color::WHITE.alpha(0.08), inset: true, ..Default::default() })
        .modal(true, cancel)
        .child(text(title).font(TextStyle::new(if mac { 13.0 } else { 16.0 }, MEDIUM)).color(t.text).wrap_anywhere())
        .child(t.small("It's gone for good, and sessions won't get it. To keep it as history instead, retire it.").wrap_anywhere())
        .child(buttons);
    panel = if mac { panel.radius(t.dialog_radius).border(0.5, Color::WHITE.alpha(0.18)) } else { panel.radius(t.dialog_radius).border(1.0, Color::BLACK.alpha(0.6)) };
    Some(scrim("confirm-memory-layer", 0.32, cancel).center().child(panel))
}

// ---------------------------------------------------------------------------
// In a session
// ---------------------------------------------------------------------------

/// Under the message a session's first turn began with: how many memories it was given.
/// Opens the workspace's memory.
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

/// Under an agent's memory save: Undo, until it's undone.
pub fn undo_line(s: &App, memory_id: &str, t: &Theme) -> El {
    let mac = t.mac();
    let mut r = row().key(format!("memory-undo-line-{memory_id}")).w_full().gap(8.0).px(if mac { 12.0 } else { 10.0 }).py(if mac { 6.0 } else { 4.0 }).center_y();
    if s.mem.undone.contains(memory_id) {
        r = r.child(icon(&ic::REOPEN, 12.0).color(t.text3)).child(t.faint("Undone: removed from workspace memory").key(format!("memory-undone-{memory_id}")));
    } else if s.mem.gone.contains(memory_id) {
        r = r.child(t.faint("Removed from workspace memory"));
    } else {
        r = r.child(icon(&ic::MEMORY, 12.0).color(t.text3)).child(t.faint("Saved to workspace memory")).child(el().grow(1.0));
        if s.mem.undoing.contains(memory_id) {
            r = r.child(t.faint("Undoing…"));
        } else {
            let id = memory_id.to_string();
            r = r.child(t.icon_act(&ic::UNDO, "Undo: remove it from memory, and bring back what it replaced", move |s| s.undo_memory_save(&id)).key(format!("memory-undo-{memory_id}")));
        }
    }
    r
}
