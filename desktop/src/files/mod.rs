//! The right panel's Changes and Files tabs: what the open session changed, and its folder
//! to browse, preview, and search (protocol 11 + protocol 40).
//!
//! - Changes is rune-kit's diff view over the host's patch.
//! - Files supports multi-tab viewing, back/forward history, recent files, jump-to-line,
//!   images (PNG/JPEG/GIF/WebP/BMP/ICO/SVG with spring zoom & pan + fullscreen lightbox),
//!   Markdown preview, Mermaid diagrams, CSV/TSV tables, Pretty JSON, binary hex + external
//!   open, fuzzy file filter, Quick Open (`⌘P`/`Ctrl+P`), in-file Find (`⌘F`/`Ctrl+F`),
//!   and fast workspace code search (`session.file_search`).

pub mod formats;
pub mod quick_open;
pub mod search;
mod view;

pub use formats::{FileFormat, ViewMode};
pub use quick_open::{quick_open_key, quick_open_layer, QuickOpenState};
pub use search::{FileFindState, FuzzyHit, PathEntry, WorkspaceSearchState};
pub use view::{changes, files, image_lightbox, toggle_button};

use crate::agentfile::{self, Opening};
use crate::bridge::{Tag, ToHost};
use crate::look::Theme;
use crate::model::{App, Conn, PanelTab, Screen};
use agenthost_proto::methods as m;
use agenthost_proto::{
    guess_mime, Session, SessionChanges, SessionFile, SessionFileSearchResult, SessionFiles,
    FILE_SEARCH_DEFAULT_LIMIT,
};
use formats::{
    detect_format, format_hex_dump, is_raster_image_mime, is_raster_image_path,
    looks_minified_json, parse_csv, pretty_json, CsvTable, HEX_PREVIEW_BYTES,
};
use rune::{TextEdit, Tx};
use rune_kit::diff::{self, DiffState, FileStatus};
use rune_kit::syntax::{self, Highlight, SyntaxTheme};
use rune_kit::{FileNode, FileTree, ImageZoom, TreeModel};
use search::{build_path_index, rank_files, WORKSPACE_SEARCH_DEBOUNCE};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

/// Maximum simultaneously open file tabs (oldest inactive tab evicted past this).
const MAX_OPEN_TABS: usize = 24;
/// Maximum recent files kept for Quick Open and the recent strip.
const MAX_RECENT_FILES: usize = 24;
/// Maximum back/forward navigation history entries.
const MAX_NAV_HISTORY: usize = 64;
/// Maximum ranked hits displayed while typing in the Files fuzzy filter.
const MAX_FILTER_HITS: usize = 200;

/// Where one of the panel's loads stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Load {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(String),
}

/// What a file's row in the tree says about it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub added: u32,
    pub removed: u32,
    pub new: bool,
}

/// Sub-mode of the Files tab when browsing/searching the repository.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilesMode {
    #[default]
    Browse,
    Search,
}

/// One stop in the open-file back/forward navigation history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavEntry {
    pub path: String,
    pub line: Option<usize>,
}

/// A file open as a tab in the Files panel.
pub struct OpenFile {
    pub path: String,
    pub load: Load,
    pub format: FileFormat,
    pub view_mode: ViewMode,
    /// Original UTF-8 text (used for Markdown, Mermaid, SVG, CSV, JSON parsing).
    pub raw_text: Rc<str>,
    /// The file's text as drawn: tabs are spaces to the next four-column stop.
    pub text: Rc<str>,
    /// Each line's bytes in `text`, without its line end.
    pub lines: Rc<[(u32, u32)]>,
    pub highlights: Rc<[Highlight]>,
    pub lang: Option<&'static str>,
    pub size: u64,
    /// `text` is only the file's start.
    pub truncated: bool,
    /// Not UTF-8 text.
    pub binary: bool,
    pub mime: String,
    /// The longest line, in characters.
    pub columns: usize,
    // Pretty-printed JSON cache.
    pub pretty_text: Option<Rc<str>>,
    pub pretty_lines: Option<Rc<[(u32, u32)]>>,
    pub pretty_highlights: Option<Rc<[Highlight]>>,
    pub pretty_columns: usize,
    // Parsed CSV/TSV table cache.
    pub csv: Option<Rc<CsvTable>>,
    // Image viewer state.
    pub image: Option<rune::Image>,
    pub image_decoded: bool,
    pub image_error: Option<String>,
    pub image_loading: bool,
    pub zoom: ImageZoom,
    /// Light matte canvas backdrop for inspecting dark transparent SVGs/PNGs.
    pub light_canvas: bool,
    // Binary hex preview & external opener status.
    pub hex_preview: Option<Rc<str>>,
    pub hex_loading: bool,
    pub external_loading: bool,
    // In-file Find & Jump-to-Line.
    pub find: FileFindState,
    pub goto_open: bool,
    pub goto_input: TextEdit,
    /// 0-indexed line highlighted by a Jump-to-Line or search-result jump.
    pub highlight_line: Option<usize>,
    /// Pending 0-indexed line to scroll into view on the next poll pass.
    pub pending_scroll_line: Option<usize>,
}

pub struct FilesState {
    /// The session all of this belongs to.
    pub session: Option<String>,
    pub diff: DiffState,
    pub changes: Load,
    pub branch: String,
    /// What the changes are measured against ("origin/main"), when the host says.
    pub against: Option<String>,
    /// The patch was too long: some files are missing from it.
    pub changes_truncated: bool,
    /// Lines added and removed per path, from the diff, for the tree's rows.
    pub counts: HashMap<String, Change>,
    pub tree: TreeModel<FileNode<Change>>,
    pub paths: Vec<String>,
    /// Pre-lowercased path index built once when `session.files` arrives for instant fuzzy scoring.
    pub path_index: Vec<PathEntry>,
    pub listing: Load,
    pub listing_truncated: bool,
    pub mode: FilesMode,
    pub filter: TextEdit,
    /// Ranked fuzzy filter hits when `filter.text` is non-empty.
    pub filter_hits: Vec<FuzzyHit>,
    pub filter_sel: usize,
    /// Workspace code search (`session.file_search`, protocol 40).
    pub search: WorkspaceSearchState,
    /// Multi-tab open files; `active_tab == None` shows the Tree/Search view while keeping tabs alive.
    pub tabs: Vec<OpenFile>,
    pub active_tab: Option<usize>,
    /// Back/forward navigation stack across opened files and line jumps.
    pub nav_history: Vec<NavEntry>,
    pub nav_pos: Option<usize>,
    /// Recently opened file paths (MRU, newest first).
    pub recent_files: Vec<String>,
    /// Quick Open (`⌘P` / `Ctrl+P`) modal state.
    pub quick_open: QuickOpenState,
    /// Fullscreen image lightbox for the given open-file path.
    pub image_lightbox: Option<String>,
    pub lightbox_zoom: ImageZoom,
    pub fallback_zoom: ImageZoom,
    /// Key of an input to focus on the next poll frame.
    pub focus_wanted: Option<&'static str>,
    /// The agent finished a turn since these loaded.
    pub stale: bool,
}

impl Default for FilesState {
    fn default() -> Self {
        FilesState {
            session: None,
            diff: DiffState::default(),
            changes: Load::Idle,
            branch: String::new(),
            against: None,
            changes_truncated: false,
            counts: HashMap::new(),
            tree: TreeModel::default(),
            paths: Vec::new(),
            path_index: Vec::new(),
            listing: Load::Idle,
            listing_truncated: false,
            mode: FilesMode::Browse,
            filter: TextEdit::new(""),
            filter_hits: Vec::new(),
            filter_sel: 0,
            search: WorkspaceSearchState::default(),
            tabs: Vec::new(),
            active_tab: None,
            nav_history: Vec::new(),
            nav_pos: None,
            recent_files: Vec::new(),
            quick_open: QuickOpenState::default(),
            image_lightbox: None,
            lightbox_zoom: ImageZoom::new(),
            fallback_zoom: ImageZoom::new(),
            focus_wanted: None,
            stale: false,
        }
    }
}

impl FilesState {
    /// Currently visible open file tab, if any.
    pub fn open(&self) -> Option<&OpenFile> {
        self.active_tab.and_then(|i| self.tabs.get(i))
    }

    pub fn open_mut(&mut self) -> Option<&mut OpenFile> {
        self.active_tab.and_then(|i| self.tabs.get_mut(i))
    }

    pub fn tab_by_path(&self, path: &str) -> Option<&OpenFile> {
        self.tabs.iter().find(|t| t.path == path)
    }

    pub fn tab_by_path_mut(&mut self, path: &str) -> Option<&mut OpenFile> {
        self.tabs.iter_mut().find(|t| t.path == path)
    }

    pub fn active_zoom_mut(&mut self) -> &mut ImageZoom {
        if let Some(i) = self.active_tab {
            if let Some(tab) = self.tabs.get_mut(i) {
                return &mut tab.zoom;
            }
        }
        &mut self.fallback_zoom
    }

    pub fn active_find_query_mut(&mut self) -> &mut TextEdit {
        if let Some(i) = self.active_tab {
            if let Some(tab) = self.tabs.get_mut(i) {
                return &mut tab.find.query;
            }
        }
        &mut self.filter
    }

    pub fn active_goto_input_mut(&mut self) -> &mut TextEdit {
        if let Some(i) = self.active_tab {
            if let Some(tab) = self.tabs.get_mut(i) {
                return &mut tab.goto_input;
            }
        }
        &mut self.filter
    }

    pub fn can_nav_back(&self) -> bool {
        self.nav_pos.is_some_and(|p| p > 0)
    }

    pub fn can_nav_forward(&self) -> bool {
        self.nav_pos.is_some_and(|p| p + 1 < self.nav_history.len())
    }

    /// Rank up to `limit` files matching `query` (used by Quick Open and Command Palette).
    pub fn fuzzy_hits(&self, query: &str, limit: usize) -> Vec<FuzzyHit> {
        rank_files(query, &self.path_index, &self.recent_files, &self.counts, limit)
    }
}

/// `text` with each tab as spaces to the next four-column stop.
pub fn expand_tabs(text: &str) -> String {
    if !text.contains('\t') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut col = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let n = 4 - col % 4;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            }
            '\n' => {
                out.push(c);
                col = 0;
            }
            c => {
                out.push(c);
                col += 1;
            }
        }
    }
    out
}

/// Each line's byte range in `text`, without `\n` or `\r\n`, and the longest in characters.
fn line_ranges(text: &str) -> (Vec<(u32, u32)>, usize) {
    let mut lines = Vec::new();
    let mut columns = 0;
    let mut at = 0;
    for l in text.split_inclusive('\n') {
        let body = l.strip_suffix('\n').unwrap_or(l);
        let body = body.strip_suffix('\r').unwrap_or(body);
        lines.push((at as u32, (at + body.len()) as u32));
        columns = columns.max(body.chars().count());
        at += l.len();
    }
    (lines, columns)
}

impl OpenFile {
    pub fn loading(path: &str) -> OpenFile {
        let mime = guess_mime(path).to_string();
        let format = detect_format(path, Some(&mime), is_raster_image_path(path));
        OpenFile {
            path: path.to_string(),
            load: Load::Loading,
            format,
            view_mode: ViewMode::Preview,
            raw_text: "".into(),
            text: "".into(),
            lines: Rc::new([]),
            highlights: Rc::new([]),
            lang: syntax::lang_for_path(path),
            size: 0,
            truncated: false,
            binary: is_raster_image_path(path),
            mime,
            columns: 0,
            pretty_text: None,
            pretty_lines: None,
            pretty_highlights: None,
            pretty_columns: 0,
            csv: None,
            image: None,
            image_decoded: false,
            image_error: None,
            image_loading: is_raster_image_path(path),
            zoom: ImageZoom::new(),
            light_canvas: false,
            hex_preview: None,
            hex_loading: false,
            external_loading: false,
            find: FileFindState::default(),
            goto_open: false,
            goto_input: TextEdit::new(""),
            highlight_line: None,
            pending_scroll_line: None,
        }
    }

    pub fn set(&mut self, f: SessionFile, image_cache: Option<&rune::ImageCache>) {
        self.load = Load::Ready;
        self.size = f.size;
        self.truncated = f.truncated;
        self.binary = f.text.is_none();
        if let Some(m) = f.mime.filter(|m| !m.is_empty()) {
            self.mime = m;
        } else {
            self.mime = guess_mime(&self.path).to_string();
        }
        self.format = detect_format(&self.path, Some(&self.mime), self.binary);

        let raw = f.text.as_deref().unwrap_or("");
        self.raw_text = raw.into();
        let text = expand_tabs(raw);
        let (lines, columns) = line_ranges(&text);
        self.highlights = syntax::Highlighter::builtin().highlight(self.lang, &text);
        self.text = text.into();
        self.lines = lines.into();
        self.columns = columns;

        // Format-specific rich caches.
        self.pretty_text = None;
        self.pretty_lines = None;
        self.pretty_highlights = None;
        self.pretty_columns = 0;
        self.csv = None;

        match self.format {
            FileFormat::Json if !self.truncated => {
                if let Some(pretty) = pretty_json(raw) {
                    let (plines, pcols) = line_ranges(&pretty);
                    let phl = syntax::Highlighter::builtin().highlight(Some("json"), &pretty);
                    self.pretty_text = Some(pretty.into());
                    self.pretty_lines = Some(plines.into());
                    self.pretty_highlights = Some(phl);
                    self.pretty_columns = pcols;
                    // Auto-default to Pretty only when minified; otherwise preserve exact line numbers.
                    if self.highlight_line.is_none() && looks_minified_json(raw) {
                        self.view_mode = ViewMode::Preview;
                    } else {
                        self.view_mode = ViewMode::Source;
                    }
                } else {
                    self.view_mode = ViewMode::Source;
                }
            }
            FileFormat::Json => {
                self.view_mode = ViewMode::Source;
            }
            FileFormat::Csv { delimiter } => {
                self.csv = Some(Rc::new(parse_csv(raw, delimiter)));
                if self.highlight_line.is_some() {
                    self.view_mode = ViewMode::Source;
                }
            }
            FileFormat::Image { svg: true } => {
                if let Some(cache) = image_cache {
                    self.image = Some(cache.svg(raw.as_bytes().to_vec(), 960.0, 2.0));
                    self.image_decoded = false;
                    self.image_error = None;
                }
                self.image_loading = false;
                if self.highlight_line.is_some() {
                    self.view_mode = ViewMode::Source;
                }
            }
            FileFormat::Markdown | FileFormat::Mermaid => {
                if self.highlight_line.is_some() {
                    self.view_mode = ViewMode::Source;
                }
            }
            FileFormat::Code => {
                self.view_mode = ViewMode::Source;
            }
            FileFormat::Image { svg: false } | FileFormat::Binary => {}
        }

        self.recompute_find();
        if let Some(line) = self.highlight_line {
            self.pending_scroll_line = Some(line);
        }
    }

    pub fn set_image_bytes(
        &mut self,
        mime: String,
        size: u64,
        bytes: Vec<u8>,
        image_cache: Option<&rune::ImageCache>,
    ) {
        self.load = Load::Ready;
        self.image_loading = false;
        self.binary = true;
        self.size = size;
        if !mime.is_empty() {
            self.mime = mime;
        }
        self.format = FileFormat::Image { svg: false };
        self.view_mode = ViewMode::Preview;
        match image_cache {
            Some(cache) => {
                self.image = Some(cache.load(bytes));
                self.image_decoded = false;
                self.image_error = None;
                self.zoom.reset();
            }
            None => {
                self.image = None;
                self.image_error = Some("Images can't be decoded in this environment.".into());
            }
        }
    }

    /// Whether this tab is currently showing a code/line-based view (eligible for Jump-to-Line & Find).
    pub fn shows_code_lines(&self) -> bool {
        if self.load != Load::Ready || self.binary {
            return false;
        }
        match self.format {
            FileFormat::Code => true,
            FileFormat::Json => true, // both Pretty and Raw are syntax-highlighted code lines
            FileFormat::Markdown
            | FileFormat::Mermaid
            | FileFormat::Csv { .. }
            | FileFormat::Image { svg: true } => self.view_mode == ViewMode::Source,
            FileFormat::Image { svg: false } | FileFormat::Binary => false,
        }
    }

    /// Whether this file has UTF-8 text lines (even if currently in Preview mode).
    pub fn has_text_lines(&self) -> bool {
        self.load == Load::Ready && !self.binary && !self.lines.is_empty()
    }

    /// Active `(text, lines, highlights, max_columns)` for the code renderer & in-file Find.
    pub fn active_code(&self) -> (&str, &[(u32, u32)], &[Highlight], usize) {
        if self.format == FileFormat::Json && self.view_mode == ViewMode::Preview {
            if let (Some(t), Some(l), Some(h)) =
                (&self.pretty_text, &self.pretty_lines, &self.pretty_highlights)
            {
                return (t.as_ref(), l.as_ref(), h.as_ref(), self.pretty_columns);
            }
        }
        (self.text.as_ref(), self.lines.as_ref(), self.highlights.as_ref(), self.columns)
    }

    pub fn active_line_count(&self) -> usize {
        self.active_code().1.len()
    }

    /// The syntax colours of line `i`, as spans of that line.
    pub fn spans(&self, i: usize, theme: &SyntaxTheme) -> Vec<rune::Span> {
        let (_, lines, highlights, _) = self.active_code();
        let (a, b) = lines[i];
        let (a, b) = (a as usize, b as usize);
        let first = highlights.partition_point(|(r, _)| r.end <= a);
        let mut out = Vec::new();
        for (r, p) in &highlights[first..] {
            if r.start >= b {
                break;
            }
            let (s, e) = (r.start.max(a) - a, r.end.min(b) - a);
            if s < e {
                out.extend(theme.spans(&[(s..e, *p)], 0));
            }
        }
        out
    }

    pub fn recompute_find(&mut self) {
        if self.format == FileFormat::Json && self.view_mode == ViewMode::Preview {
            if let (Some(t), Some(l)) = (self.pretty_text.clone(), self.pretty_lines.clone()) {
                self.find.recompute(&t, &l);
                return;
            }
        }
        let text = self.text.clone();
        let lines = self.lines.clone();
        self.find.recompute(&text, &lines);
    }
}

/// "48 KB", for sizes in headers and notes.
pub(crate) fn size_label(n: u64) -> String {
    match n {
        0..1024 => format!("{n} bytes"),
        1024..1_048_576 => format!("{} KB", n.div_ceil(1024)),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

/// Scroll container key for the active code view of `path`.
pub(crate) fn code_scroll_key(path: &str) -> String {
    format!("file-scroll-{path}")
}

impl App {
    /// The session the Changes and Files tabs are about: the one on screen.
    pub(crate) fn files_session(&self) -> Option<&Session> {
        match &self.screen {
            Screen::Session(id) => self
                .sessions
                .iter()
                .find(|x| &x.session_id == id)
                .or_else(|| self.archived.iter().find(|x| &x.session_id == id)),
            _ => None,
        }
    }

    fn files_host_ok(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.protocol_version >= 11)
    }

    /// Host supports protocol 40 (`session.file_read_bytes`, `session.file_search`).
    pub fn files_v2_ok(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.protocol_version >= 40)
    }

    /// The Files tab shows: a session is open, on a host that can list its folder.
    pub fn files_available(&self) -> bool {
        self.files_host_ok() && self.files_session().is_some()
    }

    /// The Changes tab shows: the open session works on a branch of its own.
    pub fn changes_available(&self) -> bool {
        self.files_host_ok() && self.files_session().is_some_and(|x| x.worktree.is_some())
    }

    /// How many files the open session changed, once that is known.
    pub fn changed_files(&self) -> Option<usize> {
        let id = self.files_session()?.session_id.as_str();
        (self.browse.session.as_deref() == Some(id) && self.browse.changes == Load::Ready)
            .then(|| self.browse.diff.files().len())
    }

    /// Bring the tabs' state in step with the session on screen, and load what the shown
    /// tab needs. Called when a tab is shown and when the screen changes.
    pub fn files_sync(&mut self) {
        let Some(tab) = self.panel_shown().filter(|t| matches!(t, PanelTab::Changes | PanelTab::Files)) else {
            return;
        };
        let Some(id) = self.files_session().map(|x| x.session_id.clone()) else {
            return;
        };
        if self.browse.session.as_deref() != Some(&id) {
            self.browse = FilesState { session: Some(id), ..Default::default() };
        }
        if self.conn != Conn::Connected {
            return;
        }
        let stale = std::mem::take(&mut self.browse.stale);
        if self.changes_available() && (stale || self.browse.changes == Load::Idle) {
            self.load_changes();
        }
        if tab == PanelTab::Files {
            if stale || self.browse.listing == Load::Idle {
                self.load_files();
            }
            if stale {
                self.reload_open_file();
            }
        }
    }

    /// Ensure `session.files` is loaded for the active session (e.g. when opening Quick Open).
    pub fn ensure_files_listed(&mut self) {
        let Some(id) = self.files_session().map(|x| x.session_id.clone()) else {
            return;
        };
        if self.browse.session.as_deref() != Some(&id) {
            self.browse = FilesState { session: Some(id), ..Default::default() };
        }
        if self.conn == Conn::Connected && self.browse.listing == Load::Idle {
            self.load_files();
        }
    }

    /// Refresh: ask again for everything the tabs show.
    pub fn files_refresh(&mut self) {
        self.browse.stale = true;
        self.files_sync();
        if self.browse.mode == FilesMode::Search && !self.browse.search.query.text.is_empty() {
            self.run_file_search_now();
        }
    }

    /// The agent's turn in `session` ended: what the tabs show may be old.
    pub fn files_turn_ended(&mut self, session: &str) {
        if self.browse.session.as_deref() == Some(session) {
            self.browse.stale = true;
            self.files_sync();
        }
    }

    fn load_changes(&mut self) {
        let Some(id) = self.browse.session.clone() else { return };
        if self.browse.changes != Load::Ready {
            self.browse.changes = Load::Loading;
        }
        self.call(Tag::Changes(id.clone()), m::SESSION_CHANGES, json!({"session_id": id}));
    }

    fn load_files(&mut self) {
        let Some(id) = self.browse.session.clone() else { return };
        if self.browse.listing != Load::Ready {
            self.browse.listing = Load::Loading;
        }
        self.call(Tag::Files(id.clone()), m::SESSION_FILES, json!({"session_id": id}));
    }

    fn reload_open_file(&mut self) {
        let (Some(id), Some(path)) = (
            self.browse.session.clone(),
            self.browse.open().map(|f| f.path.clone()),
        ) else {
            return;
        };
        if is_raster_image_path(&path) && self.files_v2_ok() {
            self.request_file_bytes(&id, &path, None, None);
        } else {
            self.call(
                Tag::FileRead { session: id.clone(), path: path.clone() },
                m::SESSION_FILE_READ,
                json!({"session_id": id, "path": path}),
            );
        }
    }

    fn request_file_bytes(
        &self,
        session_id: &str,
        path: &str,
        max_bytes: Option<usize>,
        save_to: Option<PathBuf>,
    ) {
        if let Some(b) = &self.bridge {
            b.send(ToHost::ReadSessionFileBytes {
                session_id: session_id.to_string(),
                path: path.to_string(),
                max_bytes,
                save_to,
            });
        }
    }

    pub fn changes_loaded(&mut self, session: &str, r: Result<SessionChanges, String>) {
        if self.browse.session.as_deref() != Some(session) {
            return;
        }
        match r {
            Ok(c) => {
                let files = diff::parse(&c.patch);
                self.browse.counts = files
                    .iter()
                    .map(|f| {
                        (
                            f.path().to_string(),
                            Change {
                                added: f.additions() as u32,
                                removed: f.deletions() as u32,
                                new: f.status == FileStatus::Added,
                            },
                        )
                    })
                    .collect();
                self.browse.diff.set_files(files);
                self.browse.branch = c.branch;
                self.browse.against = c.against;
                self.browse.changes_truncated = c.truncated;
                self.browse.changes = Load::Ready;
                if self.browse.listing == Load::Ready {
                    self.rebuild_tree();
                }
            }
            Err(e) => self.browse.changes = Load::Failed(e),
        }
    }

    pub fn files_listed(&mut self, session: &str, r: Result<SessionFiles, String>) {
        if self.browse.session.as_deref() != Some(session) {
            return;
        }
        match r {
            Ok(f) => {
                self.browse.path_index = build_path_index(&f.files);
                self.browse.paths = f.files;
                self.browse.listing_truncated = f.truncated;
                self.browse.listing = Load::Ready;
                self.rebuild_tree();
            }
            Err(e) => self.browse.listing = Load::Failed(e),
        }
    }

    /// The tree from the listed paths, keeping which folders were open and the row chosen.
    fn rebuild_tree(&mut self) {
        let f = &mut self.browse;
        let mut open = Vec::new();
        let mut stack: Vec<String> = f.tree.children(None).map(str::to_string).collect();
        while let Some(id) = stack.pop() {
            if f.tree.has_children(&id) && f.tree.is_expanded(&id) {
                stack.extend(f.tree.children(Some(&id)).map(str::to_string));
                open.push(id);
            }
        }
        let cursor = f.tree.cursor().map(str::to_string);
        let counts = &f.counts;
        f.tree = FileTree::new().key("files-tree").build(
            f.paths
                .iter()
                .map(|p| (p.as_str(), counts.get(p).copied().unwrap_or_default())),
        );
        for id in open {
            if f.tree.contains(&id) {
                f.tree.set_expanded(&id, true);
            }
        }
        if let Some(id) = cursor.filter(|id| f.tree.contains(id)) {
            f.tree.select(&id);
        }
        self.apply_file_filter();
    }

    pub fn apply_file_filter(&mut self) {
        let q = self.browse.filter.text.trim().to_string();
        if q.is_empty() {
            self.browse.tree.clear_filter();
            self.browse.filter_hits.clear();
            self.browse.filter_sel = 0;
        } else {
            let ql = q.to_lowercase();
            self.browse.tree.filter(|n| n.path.to_lowercase().contains(&ql));
            self.browse.filter_hits = self.browse.fuzzy_hits(&q, MAX_FILTER_HITS);
            self.browse.filter_sel = 0;
        }
    }

    // ---- Multi-tab file opening, switching, closing & history ----------------------------

    fn record_recent(&mut self, path: &str) {
        self.browse.recent_files.retain(|p| p != path);
        self.browse.recent_files.insert(0, path.to_string());
        self.browse.recent_files.truncate(MAX_RECENT_FILES);
    }

    fn push_nav(&mut self, path: &str, line: Option<usize>) {
        let entry = NavEntry { path: path.to_string(), line };
        if let Some(pos) = self.browse.nav_pos {
            if self.browse.nav_history.get(pos) == Some(&entry) {
                return;
            }
            self.browse.nav_history.truncate(pos + 1);
        }
        self.browse.nav_history.push(entry);
        if self.browse.nav_history.len() > MAX_NAV_HISTORY {
            let drop_n = self.browse.nav_history.len() - MAX_NAV_HISTORY;
            self.browse.nav_history.drain(0..drop_n);
        }
        self.browse.nav_pos = Some(self.browse.nav_history.len() - 1);
    }

    /// Open `path` of the session's folder in a tab inside the Files panel.
    pub fn open_file(&mut self, path: &str) {
        self.open_file_inner(path, None, true);
    }

    /// Open `path` and jump directly to 1-indexed `line` (if given).
    pub fn open_file_at(&mut self, path: &str, line: Option<usize>) {
        self.open_file_inner(path, line, true);
    }

    fn open_file_inner(&mut self, path: &str, line_1based: Option<usize>, record_nav: bool) {
        // Ensure browse.session is synced with the active session if panel was hidden.
        if self.browse.session.is_none() {
            if let Some(id) = self.files_session().map(|x| x.session_id.clone()) {
                self.browse.session = Some(id);
            }
        }
        let Some(id) = self.browse.session.clone() else { return };
        if self.browse.tree.get(path).is_some_and(|n| n.dir) {
            return;
        }
        self.record_recent(path);
        if record_nav {
            self.push_nav(path, line_1based);
        }

        let target_0based = line_1based.map(|l| l.saturating_sub(1));
        if let Some(idx) = self.browse.tabs.iter().position(|t| t.path == path) {
            self.browse.active_tab = Some(idx);
            if let Some(l0) = target_0based {
                let tab = &mut self.browse.tabs[idx];
                if tab.format.has_toggle() && tab.format != FileFormat::Json && tab.format != FileFormat::Binary {
                    tab.view_mode = ViewMode::Source;
                }
                let clamped = if tab.active_line_count() > 0 {
                    l0.min(tab.active_line_count() - 1)
                } else {
                    l0
                };
                tab.highlight_line = Some(clamped);
                tab.pending_scroll_line = Some(clamped);
            }
            self.show_panel(PanelTab::Files);
            return;
        }

        // Evict the oldest inactive tab if at capacity.
        if self.browse.tabs.len() >= MAX_OPEN_TABS {
            let evict = (0..self.browse.tabs.len()).find(|&i| Some(i) != self.browse.active_tab).unwrap_or(0);
            self.browse.tabs.remove(evict);
            if let Some(act) = self.browse.active_tab {
                if evict < act {
                    self.browse.active_tab = Some(act - 1);
                }
            }
        }

        let mut tab = OpenFile::loading(path);
        if let Some(l0) = target_0based {
            tab.highlight_line = Some(l0);
            tab.pending_scroll_line = Some(l0);
        }
        self.browse.tabs.push(tab);
        self.browse.active_tab = Some(self.browse.tabs.len() - 1);
        self.show_panel(PanelTab::Files);

        if is_raster_image_path(path) && self.files_v2_ok() {
            self.request_file_bytes(&id, path, None, None);
        } else {
            self.call(
                Tag::FileRead { session: id.clone(), path: path.to_string() },
                m::SESSION_FILE_READ,
                json!({"session_id": id, "path": path}),
            );
        }
    }

    /// Switch to an already-open tab by index.
    pub fn select_file_tab(&mut self, idx: usize) {
        if let Some(path) = self.browse.tabs.get(idx).map(|t| t.path.clone()) {
            self.browse.active_tab = Some(idx);
            self.record_recent(&path);
            self.push_nav(&path, None);
        }
    }

    /// Close one open file tab by index, activating its neighbor or returning to the file list.
    pub fn close_file_tab(&mut self, idx: usize) {
        if idx >= self.browse.tabs.len() {
            return;
        }
        let closed_path = self.browse.tabs.remove(idx).path;
        if self.browse.image_lightbox.as_deref() == Some(closed_path.as_str()) {
            self.browse.image_lightbox = None;
        }
        self.browse.active_tab = match self.browse.active_tab {
            None => None,
            Some(_act) if self.browse.tabs.is_empty() => None,
            Some(act) if act == idx => Some(idx.min(self.browse.tabs.len() - 1)),
            Some(act) if idx < act => Some(act - 1),
            Some(act) => Some(act),
        };
    }

    /// Close the active file tab (used by `⌘W` / `Ctrl+Shift+W`).
    pub fn close_active_file_tab(&mut self) {
        if let Some(idx) = self.browse.active_tab {
            self.close_file_tab(idx);
        }
    }

    /// Return from an open file to the file tree / search view (tabs remain open in the strip).
    pub fn close_file(&mut self) {
        self.browse.active_tab = None;
    }

    pub fn nav_back(&mut self) {
        let Some(pos) = self.browse.nav_pos.filter(|&p| p > 0) else { return };
        let next_pos = pos - 1;
        let entry = self.browse.nav_history[next_pos].clone();
        self.browse.nav_pos = Some(next_pos);
        self.open_file_inner(&entry.path, entry.line, false);
    }

    pub fn nav_forward(&mut self) {
        let Some(pos) = self.browse.nav_pos.filter(|&p| p + 1 < self.browse.nav_history.len()) else {
            return;
        };
        let next_pos = pos + 1;
        let entry = self.browse.nav_history[next_pos].clone();
        self.browse.nav_pos = Some(next_pos);
        self.open_file_inner(&entry.path, entry.line, false);
    }

    // ---- File read & binary response handlers --------------------------------------------

    pub fn file_read(&mut self, session: &str, path: &str, r: Result<SessionFile, String>) {
        if self.browse.session.as_deref() != Some(session) {
            return;
        }
        let v2 = self.files_v2_ok();
        let mut fetch_image = false;
        let mut fetch_hex = false;
        {
            let cache = self.image_cache.as_ref();
            let Some(f) = self.browse.tab_by_path_mut(path) else { return };
            match r {
                Ok(file) => {
                    f.set(file, cache);
                    if f.format == (FileFormat::Image { svg: false }) && v2 {
                        f.image_loading = true;
                        fetch_image = true;
                    } else if f.format == FileFormat::Binary && f.size > 0 && v2 {
                        f.hex_loading = true;
                        fetch_hex = true;
                    }
                }
                // A reload that failed (the file was deleted) leaves what was read.
                Err(e) if f.load != Load::Ready => f.load = Load::Failed(e),
                Err(_) => {}
            }
        }
        if fetch_image {
            self.request_file_bytes(session, path, None, None);
        } else if fetch_hex {
            self.request_file_bytes(session, path, Some(HEX_PREVIEW_BYTES), None);
        }
    }

    pub fn file_bytes_loaded(
        &mut self,
        session: &str,
        path: &str,
        r: Result<(String, u64, Vec<u8>), String>,
    ) {
        if self.browse.session.as_deref() != Some(session) {
            return;
        }
        let cache = self.image_cache.as_ref();
        let Some(f) = self.browse.tab_by_path_mut(path) else { return };
        match r {
            Ok((mime, size, bytes)) => {
                if f.image_loading || is_raster_image_mime(&mime) || is_raster_image_path(path) {
                    f.set_image_bytes(mime, size, bytes, cache);
                } else {
                    f.hex_loading = false;
                    f.size = size;
                    if !mime.is_empty() {
                        f.mime = mime;
                    }
                    f.hex_preview = Some(format_hex_dump(&bytes).into());
                }
            }
            Err(e) => {
                if f.image_loading {
                    f.image_loading = false;
                    f.image_error = Some(e.clone());
                    if f.load != Load::Ready {
                        f.load = Load::Failed(e);
                    }
                } else {
                    f.hex_loading = false;
                }
            }
        }
    }

    pub fn file_downloaded(&mut self, session: &str, path: &str, r: Result<PathBuf, String>) {
        if self.browse.session.as_deref() == Some(session) {
            if let Some(f) = self.browse.tab_by_path_mut(path) {
                f.external_loading = false;
            }
        }
        match r {
            Ok(saved) => {
                let name = saved
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                if agentfile::opens_here(&name) {
                    self.open_files.push(Opening::Open(saved));
                } else {
                    self.notice = Some(format!(
                        "{name} could run a program, so it was saved in Downloads/AgentOS without opening."
                    ));
                    self.open_files.push(Opening::Reveal(saved));
                }
            }
            Err(e) => self.error = Some(format!("Could not open {path}: {e}")),
        }
    }

    /// Resolve a session file to a local disk path when connected locally and the file exists.
    fn local_session_file_path(&self, rel: &str) -> Option<PathBuf> {
        if !self.admin || self.link_remote {
            return None;
        }
        let sess = self.files_session()?;
        let root = if let Some(wt) = &sess.worktree {
            PathBuf::from(&wt.path)
        } else {
            let ws = self.workspace(&sess.workspace_id)?;
            PathBuf::from(&ws.path)
        };
        let full = root.join(rel);
        full.is_file().then_some(full)
    }

    /// Open a session file in the system's app (or reveal in Finder/folder).
    pub fn open_file_externally(&mut self, path: &str, reveal_only: bool) {
        if let Some(full) = self.local_session_file_path(path) {
            let name = full
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if reveal_only {
                self.open_files.push(Opening::Reveal(full));
            } else if agentfile::opens_here(&name) {
                self.open_files.push(Opening::Open(full));
            } else {
                self.notice = Some(format!(
                    "{name} could run a program, so it was shown in its folder instead of opened."
                ));
                self.open_files.push(Opening::Reveal(full));
            }
            return;
        }
        let Some(sid) = self.browse.session.clone() else { return };
        if !self.files_v2_ok() {
            self.notice = Some("Update the host to download and open remote files.".into());
            return;
        }
        if let Some(f) = self.browse.tab_by_path_mut(path) {
            if f.external_loading {
                return;
            }
            f.external_loading = true;
        }
        self.request_file_bytes(&sid, path, None, Some(agentfile::save_folder()));
    }

    // ---- View mode, Jump-to-Line & In-File Find ------------------------------------------

    pub fn set_file_view_mode(&mut self, mode: ViewMode) {
        let Some(f) = self.browse.open_mut() else { return };
        if f.view_mode == mode {
            return;
        }
        f.view_mode = mode;
        f.recompute_find();
    }

    pub fn open_file_find(&mut self, tx: &mut Tx) {
        let Some(f) = self.browse.open_mut() else { return };
        if !f.has_text_lines() {
            return;
        }
        if !f.shows_code_lines() {
            f.view_mode = ViewMode::Source;
        }
        f.find.open = true;
        f.goto_open = false;
        f.recompute_find();
        self.browse.focus_wanted = Some("file-find-input");
        tx.focus_when_shown("file-find-input", false);
    }

    pub fn close_file_find(&mut self) {
        if let Some(f) = self.browse.open_mut() {
            f.find.open = false;
        }
    }

    pub fn file_find_changed(&mut self) {
        let Some(f) = self.browse.open_mut() else { return };
        f.recompute_find();
        if let Some(m) = f.find.matches.get(f.find.current) {
            f.pending_scroll_line = Some(m.line);
        }
    }

    pub fn file_find_step(&mut self, forward: bool) {
        let Some(f) = self.browse.open_mut() else { return };
        let line = if forward { f.find.next() } else { f.find.prev() };
        if let Some(l) = line {
            f.pending_scroll_line = Some(l);
        }
    }

    pub fn open_goto_line(&mut self, tx: &mut Tx) {
        let Some(f) = self.browse.open_mut() else { return };
        if !f.has_text_lines() {
            return;
        }
        if !f.shows_code_lines() {
            f.view_mode = ViewMode::Source;
        }
        f.goto_open = true;
        f.goto_input.replace_text("");
        self.browse.focus_wanted = Some("file-goto-input");
        tx.focus_when_shown("file-goto-input", false);
    }

    pub fn close_goto_line(&mut self) {
        if let Some(f) = self.browse.open_mut() {
            f.goto_open = false;
        }
    }

    pub fn jump_to_line(&mut self, line_1based: usize) {
        let path_for_nav = {
            let Some(f) = self.browse.open_mut() else { return };
            if !f.has_text_lines() {
                return;
            }
            if !f.shows_code_lines() {
                f.view_mode = ViewMode::Source;
            }
            let total = f.active_line_count();
            if total == 0 {
                return;
            }
            let clamped = line_1based.clamp(1, total) - 1;
            f.highlight_line = Some(clamped);
            f.pending_scroll_line = Some(clamped);
            f.goto_open = false;
            (f.path.clone(), clamped + 1)
        };
        self.push_nav(&path_for_nav.0, Some(path_for_nav.1));
    }

    pub fn submit_goto_line(&mut self) {
        let parsed = self
            .browse
            .open()
            .and_then(|f| f.goto_input.text.trim().trim_start_matches(':').parse::<usize>().ok());
        if let Some(n) = parsed.filter(|&n| n > 0) {
            self.jump_to_line(n);
        } else {
            self.close_goto_line();
        }
    }

    // ---- Workspace Code Search (`session.file_search`, protocol 40) ----------------------

    pub fn open_file_search(&mut self, tx: &mut Tx) {
        self.show_panel(PanelTab::Files);
        self.browse.active_tab = None;
        self.browse.mode = FilesMode::Search;
        self.browse.focus_wanted = Some("files-search-input");
        tx.focus_when_shown("files-search-input", false);
    }

    pub fn schedule_file_search(&mut self) {
        let q = self.browse.search.query.text.trim();
        if q.is_empty() {
            self.browse.search.due = None;
            self.browse.search.clear_results();
            return;
        }
        self.browse.search.due = Some(Instant::now() + WORKSPACE_SEARCH_DEBOUNCE);
    }

    pub fn run_file_search_now(&mut self) {
        self.browse.search.due = None;
        let Some(sid) = self.browse.session.clone() else { return };
        let q = self.browse.search.query.text.clone();
        if q.trim().is_empty() {
            self.browse.search.clear_results();
            return;
        }
        if !self.files_v2_ok() {
            self.browse.search.load = Load::Failed("This host is too old for workspace code search (requires protocol 40).".into());
            return;
        }
        let key = self.browse.search.request_key();
        self.browse.search.gen = self.browse.search.gen.wrapping_add(1);
        let gen = self.browse.search.gen;
        self.browse.search.last_sent = key;
        self.browse.search.load = Load::Loading;
        let path_filter = self.browse.search.path_filter.text.trim().to_string();
        let mut params = json!({
            "session_id": sid,
            "query": q,
            "case_sensitive": self.browse.search.case_sensitive,
            "regex": self.browse.search.regex,
            "limit": FILE_SEARCH_DEFAULT_LIMIT,
        });
        if !path_filter.is_empty() {
            params["path_filter"] = json!(path_filter);
        }
        self.call(
            Tag::FileSearch { session: sid, gen },
            m::SESSION_FILE_SEARCH,
            params,
        );
    }

    pub fn file_search_loaded(
        &mut self,
        session: &str,
        gen: u64,
        r: Result<SessionFileSearchResult, String>,
    ) {
        if self.browse.session.as_deref() != Some(session) || self.browse.search.gen != gen {
            return;
        }
        match r {
            Ok(res) => self.browse.search.set_results(res.matches, res.truncated, res.elapsed_ms),
            Err(e) => {
                self.browse.search.matches.clear();
                self.browse.search.groups.clear();
                self.browse.search.load = Load::Failed(e);
            }
        }
    }

    /// Periodic tick driven by `main::poll`: advances image zoom springs, executes pending
    /// line scrolls, flushes focus requests, and fires debounced workspace code search.
    pub fn files_poll(&mut self, clock: f64, now: Instant, tx: &mut Tx) -> bool {
        let mut changed = false;

        if let Some(key) = self.browse.focus_wanted.take() {
            tx.focus_when_shown(key, false);
        }

        // Advance spring zoom/pan animations on the active image tab and lightbox.
        if self.browse.image_lightbox.is_some() && self.browse.lightbox_zoom.poll(clock, tx) {
            changed = true;
        }
        if let Some(tab) = self.browse.open_mut() {
            if !tab.image_decoded
                && tab.image.as_ref().is_some_and(|img| img.size().is_some() || img.error().is_some())
            {
                tab.image_decoded = true;
                changed = true;
            }
            if tab.format == (FileFormat::Image { svg: false })
                || (tab.format == (FileFormat::Image { svg: true }) && tab.view_mode == ViewMode::Preview)
            {
                if tab.zoom.poll(clock, tx) {
                    changed = true;
                }
            }
            if tab.shows_code_lines() {
                if let Some(line_idx) = tab.pending_scroll_line.take() {
                    let t = Theme::new(self.look);
                    let lh = t.font_mono().line_height;
                    let y = (line_idx as f32 * lh - 120.0).max(0.0);
                    tx.scroll_to_y(code_scroll_key(&tab.path), y);
                    changed = true;
                }
            }
        }

        // Debounced live workspace code search.
        if let Some(due) = self.browse.search.due {
            if now >= due {
                if self.browse.search.request_key() != self.browse.search.last_sent {
                    self.run_file_search_now();
                    changed = true;
                } else {
                    self.browse.search.due = None;
                }
            } else {
                tx.wake_after(due.saturating_duration_since(now));
            }
        }

        changed
    }

    /// From an open file to its part of the diff.
    pub fn show_file_changes(&mut self, path: &str, tx: &mut Tx) {
        self.show_panel(PanelTab::Changes);
        if let Some(i) = self.browse.diff.file_index(path) {
            self.browse.diff.set_collapsed(i, false);
            self.browse.diff.scroll_to_file(i, tx);
        }
    }

    /// Show or hide one of the two tabs. Returns whether it shows now.
    pub fn toggle_files_tab(&mut self, tab: PanelTab) -> bool {
        if self.panel_shown() == Some(tab) {
            self.panel_open = false;
            return false;
        }
        self.show_panel(tab);
        self.panel_shown() == Some(tab)
    }
}
