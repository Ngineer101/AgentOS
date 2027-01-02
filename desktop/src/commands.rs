//! Every action with a key: one table for the keys (both looks), the labels the UI shows, and
//! the macOS menu bar.

use crate::bridge::{Refresh, Tag};
use crate::look::Look;
use crate::model::{App, Menu, PanelTab, Screen, Tab};
use agenthost_proto::methods as m;
use rune::{Chord, KeyEvent, MenuItem, Tx};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    NewSession,
    QuickTask,
    Send,
    Attach,
    Dictate,
    Stop,
    Approve,
    Deny,
    NextApproval,
    PrevSession,
    NextSession,
    /// ⌘1…⌘9 (Alt+1…9): the n-th live session in the sidebar.
    Jump(u8),
    Search,
    ToggleSidebar,
    Settings,
    /// Hide the session from the list (the host ends it first if it's live).
    Archive,
    /// Fork the open session into a new standalone session.
    ForkSession,
    /// Carry the open session on with another agent: opens the list of logins.
    HandoffSession,
    /// Show or hide the side-question pane.
    ToggleSide,
    /// Show or hide pinned messages for the open session.
    TogglePinned,
    /// Show or hide the terminal (the right panel's Terminal tab).
    ToggleTerminal,
    /// Show or hide the workspace's browser (the right panel's Browser tab).
    ToggleBrowser,
    /// Show or hide what the open session changed (the right panel's Changes tab).
    ToggleChanges,
    /// Show or hide the open session's files (the right panel's Files tab).
    ToggleFiles,
    /// Quick Open file picker (`⌘P` / `Ctrl+P`).
    QuickOpen,
    /// Search code across the open session's files (`⌥⌘F` / `Ctrl+Alt+F`).
    SearchFiles,
    /// Jump to a line number in the open file (`Ctrl+G`).
    GoToLine,
    ShowFolder,
    /// Rename Session…: the header's title becomes a field.
    RenameSession,
    /// Copy the session's worktree branch name.
    CopyBranch,
    /// Scroll the open session's transcript to its first message.
    ScrollTop,
    /// Scroll the open session's transcript to its latest message.
    ScrollBottom,
    Shortcuts,
    MainMenu,
    PairPhone,
    /// Pair this app with a remote host (Settings → General).
    PairRemoteHost,
    CheckHost,
    Quit,
    /// The command palette: every action and session, by name.
    Palette,
    /// Pin or unpin the open session.
    Pin,
    /// Approve the waiting request and stop asking for its tool.
    AlwaysAllow,
    /// The Home screen: what needs you, and the numbers.
    Home,
    Automations,
    Notes,
    Memory,
    NewNote,
    NewAutomation,
    /// The composer's model, effort and fast mode.
    Model,
    /// The right panel's next and previous tab (opening the panel if it is hidden).
    NextPanelTab,
    PrevPanelTab,
    HidePanel,
    /// A new terminal or browser tab, whichever the panel shows.
    NewTab,
    CloseTab,
    /// Back to the message box from anywhere (the terminal, the browser, a list).
    FocusComposer,
    /// Walk the transcript's messages with the keyboard (see `session::message_key`).
    PrevMessage,
    NextMessage,
}

/// Every command the palette lists, in the order it shows them with nothing typed.
pub const ALL: [Cmd; 48] = [
    Cmd::NewSession,
    Cmd::QuickTask,
    Cmd::Search,
    Cmd::QuickOpen,
    Cmd::SearchFiles,
    Cmd::GoToLine,
    Cmd::NextApproval,
    Cmd::Approve,
    Cmd::Deny,
    Cmd::AlwaysAllow,
    Cmd::Stop,
    Cmd::Attach,
    Cmd::Dictate,
    Cmd::Model,
    Cmd::RenameSession,
    Cmd::ForkSession,
    Cmd::HandoffSession,
    Cmd::Pin,
    Cmd::Archive,
    Cmd::CopyBranch,
    Cmd::ShowFolder,
    Cmd::PrevMessage,
    Cmd::ScrollTop,
    Cmd::ScrollBottom,
    Cmd::ToggleTerminal,
    Cmd::ToggleBrowser,
    Cmd::ToggleChanges,
    Cmd::ToggleFiles,
    Cmd::ToggleSide,
    Cmd::TogglePinned,
    Cmd::NextPanelTab,
    Cmd::PrevPanelTab,
    Cmd::NewTab,
    Cmd::CloseTab,
    Cmd::HidePanel,
    Cmd::FocusComposer,
    Cmd::ToggleSidebar,
    Cmd::Home,
    Cmd::Automations,
    Cmd::NewAutomation,
    Cmd::Notes,
    Cmd::NewNote,
    Cmd::Memory,
    Cmd::Settings,
    Cmd::Shortcuts,
    Cmd::PairPhone,
    Cmd::PairRemoteHost,
    Cmd::CheckHost,
];

/// What the palette, the menus and the shortcuts list call `cmd`.
pub fn title(s: &App, cmd: Cmd) -> String {
    let pinned = s.current().is_some_and(|x| x.pinned_at.is_some());
    match cmd {
        Cmd::NewSession => "New Session",
        Cmd::QuickTask => "New Quick Task",
        Cmd::Send => "Send",
        Cmd::Attach => "Attach Files",
        Cmd::Dictate => "Dictate",
        Cmd::Stop => "Stop the Turn",
        Cmd::Approve => "Approve Request",
        Cmd::Deny => "Deny Request",
        Cmd::AlwaysAllow => "Approve and Don't Ask Again",
        Cmd::NextApproval => "Go to Next Waiting Approval",
        Cmd::PrevSession => "Previous Session",
        Cmd::NextSession => "Next Session",
        Cmd::Jump(n) => return format!("Go to Session {n}"),
        Cmd::Search => "Search Sessions",
        Cmd::ToggleSidebar => "Show or Hide the Sidebar",
        Cmd::Settings => if s.look.mac() { "Settings" } else { "Preferences" },
        Cmd::Archive => "Archive Session",
        Cmd::ForkSession => "Fork Session",
        Cmd::HandoffSession => "Continue With Another Agent…",
        Cmd::ToggleSide => "Show or Hide Side Questions",
        Cmd::TogglePinned => "Show or Hide Pinned Messages",
        Cmd::ToggleTerminal => "Show or Hide the Terminal",
        Cmd::ToggleBrowser => "Show or Hide the Browser",
        Cmd::ToggleChanges => "Show or Hide Changes",
        Cmd::ToggleFiles => "Show or Hide Files",
        Cmd::QuickOpen => "Quick Open File…",
        Cmd::SearchFiles => "Search in Files",
        Cmd::GoToLine => "Go to Line…",
        Cmd::ShowFolder => if s.look.mac() { "Show Session Folder in Finder" } else { "Open Session Folder" },
        Cmd::RenameSession => "Rename Session",
        Cmd::CopyBranch => "Copy Branch Name",
        Cmd::ScrollTop => "Scroll to the First Message",
        Cmd::ScrollBottom => "Scroll to the Latest Message",
        Cmd::Shortcuts => "Keyboard Shortcuts",
        Cmd::MainMenu => "Main Menu",
        Cmd::PairPhone => "Pair iPhone",
        Cmd::PairRemoteHost => "Pair with a Remote Host",
        Cmd::CheckHost => "Check Host",
        Cmd::Quit => "Quit",
        Cmd::Palette => "Command Palette",
        Cmd::Pin => if pinned { "Unpin Session" } else { "Pin Session" },
        Cmd::Home => "Home",
        Cmd::Automations => "Automations",
        Cmd::Notes => "Notes",
        Cmd::Memory => "Memory",
        Cmd::NewNote => "New Note",
        Cmd::NewAutomation => "New Automation",
        Cmd::Model => "Model, Effort and Fast Mode",
        Cmd::NextPanelTab => "Next Panel Tab",
        Cmd::PrevPanelTab => "Previous Panel Tab",
        Cmd::HidePanel => "Hide the Right Panel",
        Cmd::NewTab => "New Terminal or Browser Tab",
        Cmd::CloseTab => "Close Terminal or Browser Tab",
        Cmd::FocusComposer => "Go to the Message Box",
        Cmd::PrevMessage => "Select Messages with the Keyboard",
        Cmd::NextMessage => "Select the Next Message",
    }
    .to_string()
}

/// Other words that find `cmd` in the palette.
pub fn words(cmd: Cmd) -> &'static str {
    match cmd {
        Cmd::NewSession => "start create chat agent",
        Cmd::QuickTask => "start create scratch",
        Cmd::Search => "find filter",
        Cmd::Stop => "cancel interrupt halt",
        Cmd::Approve => "allow yes accept",
        Cmd::Deny => "refuse no reject",
        Cmd::AlwaysAllow => "always allow auto",
        Cmd::Attach => "file image upload",
        Cmd::Dictate => "voice microphone speak",
        Cmd::Model => "switch model thinking effort fast opus sonnet",
        Cmd::RenameSession => "title name",
        Cmd::Pin => "favourite favorite star keep",
        Cmd::Archive => "end close done remove hide",
        Cmd::ForkSession => "branch duplicate clone copy split",
        Cmd::HandoffSession => "handoff hand over switch change agent login limit quota claude codex gemini",
        Cmd::CopyBranch => "git clipboard",
        Cmd::ShowFolder => "reveal directory worktree files",
        Cmd::PrevMessage => "transcript navigate copy reply expand",
        Cmd::ScrollTop => "top start beginning",
        Cmd::ScrollBottom => "bottom end newest",
        Cmd::ToggleTerminal => "shell console command line",
        Cmd::ToggleBrowser => "web chromium page",
        Cmd::ToggleChanges => "diff git review",
        Cmd::ToggleFiles => "explorer tree folder",
        Cmd::QuickOpen => "file open jump fuzzy recent path",
        Cmd::SearchFiles => "grep code find content text workspace",
        Cmd::GoToLine => "line number jump scroll",
        Cmd::ToggleSide => "btw aside",
        Cmd::TogglePinned => "pinned messages bookmark steps",
        Cmd::HidePanel => "close inspector",
        Cmd::FocusComposer => "prompt input type leave terminal",
        Cmd::ToggleSidebar => "sessions list",
        Cmd::Home => "dashboard overview stats numbers needs you",
        Cmd::Automations => "schedule webhook cron",
        Cmd::NewAutomation => "schedule webhook cron create",
        Cmd::NewNote => "todo idea create",
        Cmd::Memory => "remember knowledge",
        Cmd::Settings => "preferences options config",
        Cmd::Shortcuts => "keys help cheat sheet",
        Cmd::PairPhone => "ios mobile device qr",
        Cmd::PairRemoteHost => "relay connect another computer",
        Cmd::CheckHost => "status doctor diagnose",
        _ => "",
    }
}

/// The picture beside `cmd` in the palette.
pub fn glyph(cmd: Cmd) -> &'static rune::Icon {
    use crate::icons as ic;
    match cmd {
        Cmd::NewSession | Cmd::RenameSession => &ic::COMPOSE,
        Cmd::QuickTask => &ic::BOLT,
        Cmd::Search => &ic::SEARCH,
        Cmd::Stop => &ic::STOP,
        Cmd::Approve | Cmd::AlwaysAllow => &ic::CHECK,
        Cmd::Deny => &ic::CROSS,
        Cmd::NextApproval => &ic::WARN,
        Cmd::Attach => &ic::CLIP,
        Cmd::Dictate => &ic::MIC,
        Cmd::Model => &ic::SPARKLE,
        Cmd::Pin | Cmd::TogglePinned => &ic::PIN,
        Cmd::Archive => &ic::ARCHIVE,
        Cmd::ForkSession | Cmd::CopyBranch => &ic::BRANCH,
        Cmd::HandoffSession => &ic::HANDOFF,
        Cmd::ShowFolder | Cmd::ToggleFiles => &ic::FOLDER,
        Cmd::QuickOpen => &ic::DOC,
        Cmd::SearchFiles => &ic::SEARCH,
        Cmd::GoToLine => &ic::JUMP,
        Cmd::ScrollTop => &ic::CHEVRON_UP,
        Cmd::ScrollBottom => &ic::CHEVRON_DOWN,
        Cmd::ToggleTerminal | Cmd::NewTab | Cmd::CloseTab => &ic::TERMINAL,
        Cmd::ToggleBrowser => &ic::GLOBE,
        Cmd::ToggleChanges => &ic::DIFF,
        Cmd::ToggleSide | Cmd::PrevMessage | Cmd::NextMessage | Cmd::FocusComposer => &ic::BUBBLE,
        Cmd::NextPanelTab | Cmd::PrevPanelTab | Cmd::HidePanel => &ic::INSPECTOR,
        Cmd::ToggleSidebar => &ic::SIDEBAR,
        Cmd::Home => &ic::HOME,
        Cmd::Automations | Cmd::NewAutomation => &ic::CLOCK,
        Cmd::Notes | Cmd::NewNote => &ic::NOTE,
        Cmd::Memory => &ic::MEMORY,
        Cmd::Settings => &ic::TAB_GENERAL,
        Cmd::PairPhone => &ic::PHONE,
        Cmd::PairRemoteHost | Cmd::CheckHost => &ic::PLUG_SM,
        _ => &ic::MENU,
    }
}

/// Whether `cmd` can do anything right now: the palette lists only what can.
pub fn available(s: &App, cmd: Cmd) -> bool {
    use agenthost_proto::SessionState as St;
    let session = s.current();
    let live = session.is_some_and(|x| !x.state.is_terminal() && x.archived_at.is_none());
    let tab = s.panel_shown();
    match cmd {
        Cmd::Attach | Cmd::Dictate => live,
        Cmd::Stop => session.is_some_and(|x| matches!(x.state, St::Running | St::WaitingApproval)),
        Cmd::Approve | Cmd::Deny => s.current_approval().is_some(),
        Cmd::AlwaysAllow => s.current_approval().is_some_and(|a| s.can_stop_asking(a)),
        Cmd::NextApproval => !s.approvals.is_empty(),
        Cmd::Model => live && session.is_some_and(App::has_model_settings),
        Cmd::RenameSession | Cmd::ScrollTop | Cmd::ScrollBottom | Cmd::PrevMessage | Cmd::NextMessage => session.is_some(),
        Cmd::FocusComposer => live,
        Cmd::Pin => session.is_some_and(|x| x.archived_at.is_none()) && s.has_pins(),
        Cmd::Archive => session.is_some_and(|x| x.archived_at.is_none()),
        Cmd::ForkSession => session.is_some_and(|x| s.can_fork(x)),
        Cmd::HandoffSession => session.is_some_and(|x| s.can_handoff(x)),
        Cmd::CopyBranch => session.is_some_and(|x| x.worktree.is_some()),
        Cmd::ShowFolder => session.is_some(),
        Cmd::ToggleTerminal => s.terminal_allowed(),
        Cmd::ToggleBrowser => s.browser_allowed(),
        Cmd::ToggleChanges => s.changes_available(),
        Cmd::ToggleFiles | Cmd::QuickOpen | Cmd::SearchFiles => s.files_available(),
        Cmd::GoToLine => s.files_available() && s.browse.open().is_some_and(|f| f.has_text_lines()),
        Cmd::ToggleSide => session.is_some_and(|x| s.has_side(&x.session_id)),
        Cmd::TogglePinned => session.is_some_and(|x| s.has_message_pins(&x.session_id)),
        Cmd::HidePanel => tab.is_some(),
        Cmd::NewTab => s.terminal_allowed() || s.browser_allowed(),
        Cmd::CloseTab => matches!(tab, Some(PanelTab::Terminal | PanelTab::Browser))
            || (tab == Some(PanelTab::Files) && s.browse.active_tab.is_some()),
        Cmd::Automations | Cmd::NewAutomation => s.host_has_automations(),
        Cmd::Notes | Cmd::NewNote => s.host_has_notes(),
        Cmd::Memory => s.host_has_memory(),
        Cmd::PairPhone | Cmd::PairRemoteHost | Cmd::CheckHost => s.admin,
        Cmd::MainMenu => !s.look.mac(),
        _ => true,
    }
}

const KEYED: [Cmd; 47] = [
    Cmd::Archive,
    Cmd::ForkSession,
    Cmd::NewSession,
    Cmd::QuickTask,
    Cmd::Attach,
    Cmd::Dictate,
    Cmd::Stop,
    Cmd::Approve,
    Cmd::Deny,
    Cmd::NextApproval,
    Cmd::PrevSession,
    Cmd::NextSession,
    Cmd::Search,
    Cmd::QuickOpen,
    Cmd::SearchFiles,
    Cmd::GoToLine,
    Cmd::ToggleSidebar,
    Cmd::Settings,
    Cmd::ToggleSide,
    Cmd::TogglePinned,
    Cmd::ToggleTerminal,
    Cmd::ToggleBrowser,
    Cmd::ToggleChanges,
    Cmd::ToggleFiles,
    Cmd::ShowFolder,
    Cmd::Shortcuts,
    Cmd::MainMenu,
    Cmd::Quit,
    Cmd::Send,
    Cmd::PairPhone,
    Cmd::PairRemoteHost,
    Cmd::CheckHost,
    Cmd::ScrollTop,
    Cmd::ScrollBottom,
    Cmd::Palette,
    Cmd::Pin,
    Cmd::AlwaysAllow,
    Cmd::RenameSession,
    Cmd::Model,
    Cmd::NextPanelTab,
    Cmd::PrevPanelTab,
    Cmd::NewTab,
    Cmd::CloseTab,
    Cmd::FocusComposer,
    Cmd::PrevMessage,
    Cmd::NextMessage,
    Cmd::Notes,
];

/// The chord for `cmd` in `look`, as `Chord::parse` reads it.
pub fn chord(look: Look, cmd: Cmd) -> Option<String> {
    let mac = look.mac();
    Some(match cmd {
        Cmd::NewSession => if mac { "super+n" } else { "ctrl+n" }.into(),
        Cmd::QuickTask => if mac { "super+shift+n" } else { "ctrl+shift+n" }.into(),
        Cmd::Attach => if mac { "super+shift+a" } else { "ctrl+shift+a" }.into(),
        Cmd::Dictate => if mac { "super+shift+d" } else { "ctrl+shift+d" }.into(),
        Cmd::Stop => if mac { "super+." } else { "ctrl+." }.into(),
        Cmd::Approve => if mac { "super+alt+a" } else { "alt+a" }.into(),
        Cmd::Deny => if mac { "super+alt+d" } else { "alt+d" }.into(),
        Cmd::NextApproval => if mac { "super+j" } else { "ctrl+j" }.into(),
        Cmd::PrevSession => if mac { "super+alt+up" } else { "alt+up" }.into(),
        Cmd::NextSession => if mac { "super+alt+down" } else { "alt+down" }.into(),
        Cmd::Jump(n) => format!("{}+{n}", if mac { "super" } else { "alt" }),
        Cmd::Search => if mac { "super+f" } else { "ctrl+f" }.into(),
        Cmd::ToggleSidebar => if mac { "ctrl+super+s" } else { "f9" }.into(),
        Cmd::Settings => if mac { "super+," } else { "ctrl+," }.into(),
        // Pages, Keynote and Numbers show their inspector with ⌥⌘I; GNOME pairs it with F9.
        Cmd::ToggleSide => if mac { "super+alt+i" } else { "shift+f9" }.into(),
        Cmd::TogglePinned => if mac { "super+shift+p" } else { "ctrl+shift+p" }.into(),
        // Where editors keep it: Control and the key under Escape, on both.
        Cmd::ToggleTerminal => "ctrl+`".into(),
        Cmd::ToggleBrowser => if mac { "super+shift+b" } else { "ctrl+shift+b" }.into(),
        // Where editors keep source control and the explorer.
        Cmd::ToggleChanges => if mac { "super+shift+g" } else { "ctrl+shift+g" }.into(),
        Cmd::ToggleFiles => if mac { "super+shift+e" } else { "ctrl+shift+e" }.into(),
        Cmd::QuickOpen => if mac { "super+p" } else { "ctrl+p" }.into(),
        Cmd::SearchFiles => if mac { "super+alt+f" } else { "ctrl+alt+f" }.into(),
        Cmd::GoToLine => "ctrl+g".into(),
        // ⌘⌫ would be "delete to the line's start" in the composer; ⌃⌘A is Mail's Archive.
        Cmd::Archive => if mac { "ctrl+super+a" } else { "ctrl+alt+a" }.into(),
        Cmd::ForkSession => if mac { "super+shift+f" } else { "ctrl+shift+f" }.into(),
        Cmd::ShowFolder if mac => "super+alt+r".into(),
        // Where a document view keeps its ends: ⌘↑ ⌘↓ on a Mac, Ctrl+Home Ctrl+End elsewhere.
        Cmd::ScrollTop => if mac { "super+up" } else { "ctrl+home" }.into(),
        Cmd::ScrollBottom => if mac { "super+down" } else { "ctrl+end" }.into(),
        // ⌘/ is where Mac apps keep their list of keys.
        Cmd::Shortcuts => if mac { "super+/" } else { "ctrl+shift+/" }.into(),
        Cmd::Palette => if mac { "super+k" } else { "ctrl+k" }.into(),
        Cmd::Pin => if mac { "ctrl+super+p" } else { "ctrl+alt+p" }.into(),
        Cmd::AlwaysAllow => if mac { "super+alt+shift+a" } else { "alt+shift+a" }.into(),
        Cmd::RenameSession => "f2".into(),
        Cmd::Model => if mac { "super+shift+m" } else { "ctrl+shift+m" }.into(),
        // Where browsers and editors keep their tabs.
        Cmd::NextPanelTab => "ctrl+tab".into(),
        Cmd::PrevPanelTab => "ctrl+shift+tab".into(),
        Cmd::NewTab => if mac { "super+t" } else { "ctrl+shift+t" }.into(),
        Cmd::CloseTab => if mac { "super+w" } else { "ctrl+shift+w" }.into(),
        Cmd::FocusComposer => "shift+escape".into(),
        // ⌥⌘↑↓ and Alt+↑↓ are the sessions'; these are free while the message box is empty.
        Cmd::PrevMessage => if mac { "alt+up" } else { "ctrl+up" }.into(),
        Cmd::NextMessage => if mac { "alt+down" } else { "ctrl+down" }.into(),
        Cmd::Notes => if mac { "super+shift+o" } else { "ctrl+shift+o" }.into(),
        Cmd::MainMenu if !mac => "f10".into(),
        Cmd::Quit if !mac => "ctrl+q".into(),
        _ => return None,
    })
}

/// How the UI writes `cmd`'s keys: "⌥⌘A" on macOS, "Alt+A" on GNOME.
pub fn label(look: Look, cmd: Cmd) -> String {
    let mac = look.mac();
    let s = match cmd {
        Cmd::NewSession => if mac { "⌘N" } else { "Ctrl+N" },
        Cmd::QuickTask => if mac { "⇧⌘N" } else { "Ctrl+Shift+N" },
        Cmd::Send => if mac { "↩" } else { "Enter" },
        Cmd::Attach => if mac { "⇧⌘A" } else { "Ctrl+Shift+A" },
        Cmd::Dictate => if mac { "⇧⌘D" } else { "Ctrl+Shift+D" },
        Cmd::Stop => if mac { "⌘." } else { "Ctrl+." },
        Cmd::Approve => if mac { "⌥⌘A" } else { "Alt+A" },
        Cmd::Deny => if mac { "⌥⌘D" } else { "Alt+D" },
        Cmd::NextApproval => if mac { "⌘J" } else { "Ctrl+J" },
        Cmd::PrevSession => if mac { "⌥⌘↑" } else { "Alt+↑" },
        Cmd::NextSession => if mac { "⌥⌘↓" } else { "Alt+↓" },
        Cmd::Jump(n) => return if mac { format!("⌘{n}") } else { format!("Alt+{n}") },
        Cmd::Search => if mac { "⌘F" } else { "Ctrl+F" },
        Cmd::ToggleSidebar => if mac { "⌃⌘S" } else { "F9" },
        Cmd::Settings => if mac { "⌘," } else { "Ctrl+," },
        Cmd::ToggleSide => if mac { "⌥⌘I" } else { "Shift+F9" },
        Cmd::TogglePinned => if mac { "⇧⌘P" } else { "Ctrl+Shift+P" },
        Cmd::ToggleTerminal => if mac { "⌃`" } else { "Ctrl+`" },
        Cmd::ToggleBrowser => if mac { "⇧⌘B" } else { "Ctrl+Shift+B" },
        Cmd::ToggleChanges => if mac { "⇧⌘G" } else { "Ctrl+Shift+G" },
        Cmd::ToggleFiles => if mac { "⇧⌘E" } else { "Ctrl+Shift+E" },
        Cmd::QuickOpen => if mac { "⌘P" } else { "Ctrl+P" },
        Cmd::SearchFiles => if mac { "⌥⌘F" } else { "Ctrl+Alt+F" },
        Cmd::GoToLine => if mac { "⌃G" } else { "Ctrl+G" },
        Cmd::Archive => if mac { "⌃⌘A" } else { "Ctrl+Alt+A" },
        Cmd::ForkSession => if mac { "⇧⌘F" } else { "Ctrl+Shift+F" },
        Cmd::ShowFolder => if mac { "⌥⌘R" } else { "" },
        Cmd::ScrollTop => if mac { "⌘↑" } else { "Ctrl+Home" },
        Cmd::ScrollBottom => if mac { "⌘↓" } else { "Ctrl+End" },
        Cmd::Shortcuts => if mac { "⌘/" } else { "Ctrl+?" },
        Cmd::Palette => if mac { "⌘K" } else { "Ctrl+K" },
        Cmd::Pin => if mac { "⌃⌘P" } else { "Ctrl+Alt+P" },
        Cmd::AlwaysAllow => if mac { "⇧⌥⌘A" } else { "Alt+Shift+A" },
        Cmd::RenameSession => "F2",
        Cmd::Model => if mac { "⇧⌘M" } else { "Ctrl+Shift+M" },
        Cmd::NextPanelTab => if mac { "⌃⇥" } else { "Ctrl+Tab" },
        Cmd::PrevPanelTab => if mac { "⌃⇧⇥" } else { "Ctrl+Shift+Tab" },
        Cmd::NewTab => if mac { "⌘T" } else { "Ctrl+Shift+T" },
        Cmd::CloseTab => if mac { "⌘W" } else { "Ctrl+Shift+W" },
        Cmd::FocusComposer => if mac { "⇧⎋" } else { "Shift+Esc" },
        Cmd::PrevMessage => if mac { "⌥↑" } else { "Ctrl+↑" },
        Cmd::NextMessage => if mac { "⌥↓" } else { "Ctrl+↓" },
        Cmd::Notes => if mac { "⇧⌘O" } else { "Ctrl+Shift+O" },
        Cmd::Home | Cmd::Automations | Cmd::Memory | Cmd::NewNote | Cmd::NewAutomation | Cmd::HidePanel => "",
        Cmd::MainMenu => if mac { "" } else { "F10" },
        Cmd::Quit => if mac { "⌘Q" } else { "Ctrl+Q" },
        Cmd::PairPhone | Cmd::PairRemoteHost | Cmd::CheckHost | Cmd::CopyBranch | Cmd::HandoffSession => "",
    };
    s.to_string()
}

/// How the New Session sheet writes the key that starts a session in its n-th workspace.
pub fn pick_label(look: Look, n: usize) -> String {
    if look.mac() { format!("⌘{n}") } else { format!("Ctrl+{n}") }
}

pub(crate) fn matches(look: Look, cmd: Cmd, ev: &KeyEvent, tx: &Tx) -> bool {
    let Some(spec) = chord(look, cmd) else { return false };
    let Ok(ch) = Chord::parse(&spec) else { return false };
    if ch.matches_tx(ev, tx) {
        return true;
    }
    // "Ctrl+?" is Ctrl+Shift+/ on a US layout, or the "?" key itself elsewhere.
    if cmd == Cmd::Shortcuts && !look.mac() && Chord::parse("ctrl+?").is_ok_and(|c| c.matches_tx(ev, tx)) {
        return true;
    }
    // Ctrl+K is the shell's in a terminal, so the palette has a second key that never is.
    cmd == Cmd::Palette && !look.mac() && Chord::parse("ctrl+shift+k").is_ok_and(|c| c.matches_tx(ev, tx))
}

/// The window's keys: every shortcut, both looks.
pub fn on_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let look = s.look;
    // The palette has the keyboard while it is open; its own key closes it.
    if s.palette.open {
        if matches(look, Cmd::Palette, ev, tx) {
            s.close_palette();
            return true;
        }
        return crate::palette::key(s, ev, tx);
    }
    // Quick Open has the keyboard while it is open; its own key closes it.
    if s.browse.quick_open.open {
        if matches(look, Cmd::QuickOpen, ev, tx) {
            s.close_quick_open();
            return true;
        }
        return crate::files::quick_open_key(s, ev, tx);
    }
    // Fullscreen file image lightbox takes Escape.
    if s.browse.image_lightbox.is_some() && ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() {
        if s.browse.lightbox_zoom.zoomed() {
            s.browse.lightbox_zoom.fit(tx);
        } else {
            s.browse.image_lightbox = None;
        }
        return true;
    }
    // In-file history navigation (Alt+Left / Alt+Right) when viewing a file tab.
    if s.panel_shown() == Some(PanelTab::Files)
        && s.browse.active_tab.is_some()
        && ev.mods.alt
        && !ev.mods.ctrl
        && !ev.mods.logo
        && !ev.mods.shift
    {
        if ev.key == rune::Key::Left && s.browse.can_nav_back() {
            s.nav_back();
            return true;
        }
        if ev.key == rune::Key::Right && s.browse.can_nav_forward() {
            s.nav_forward();
            return true;
        }
    }
    // Escape closes inline Go-to-Line or In-File Find bars before other handlers.
    if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && s.panel_shown() == Some(PanelTab::Files) {
        if s.browse.open().is_some_and(|f| f.goto_open) {
            s.close_goto_line();
            return true;
        }
        if s.browse.open().is_some_and(|f| f.find.open) {
            s.close_file_find();
            return true;
        }
    }
    // With the browser's address field holding the keyboard, a browser's tab keys (new,
    // close, reopen, next, a tab by number) are the browser's, as they are from its page.
    if s.web.url.focused && s.panel_shown() == Some(crate::model::PanelTab::Browser) && s.browser_tab_key(ev, tx) {
        return true;
    }
    // A message picked with the keyboard takes the keys that act on it.
    if s.msg_sel.is_some() && crate::session::message_key(s, ev, tx) {
        return true;
    }
    // ⌘↩ / Ctrl+Enter starts the session from the sheet.
    if s.new_open {
        let start = if look.mac() { "super+enter" } else { "ctrl+enter" };
        if Chord::parse(start).is_ok_and(|c| c.matches_tx(ev, tx)) {
            s.start_from_sheet();
            return true;
        }
        // ⌘1…9 / Ctrl+1…9 start a session in the sheet's n-th workspace (on a Mac, Jump's keys: see `run`).
        if !look.mac() {
            for n in 1..=9u8 {
                if Chord::parse(&format!("ctrl+{n}")).is_ok_and(|c| c.matches_tx(ev, tx)) {
                    s.start_in_workspace_at(n);
                    return true;
                }
            }
        }
    }
    // ⌘↩ / Ctrl+Enter saves the automation being edited.
    if s.auto_open && s.confirm_delete_auto.is_none() {
        let save = if look.mac() { "super+enter" } else { "ctrl+enter" };
        if Chord::parse(save).is_ok_and(|c| c.matches_tx(ev, tx)) {
            s.save_automation();
            return true;
        }
    }
    // ⌘↩ / Ctrl+Enter saves the note being written.
    if s.screen == crate::model::Screen::Notes && !s.new_open && s.settings.is_none() && s.confirm_delete_note.is_none() {
        let save = if look.mac() { "super+enter" } else { "ctrl+enter" };
        if Chord::parse(save).is_ok_and(|c| c.matches_tx(ev, tx)) {
            s.save_note();
            return true;
        }
    }
    if s.popup_menu.as_ref().is_some_and(|p| p.is_open()) && ev.key == rune::Key::Escape {
        s.popup_menu = None;
        tx.resolve_popup_menu(None);
        return true;
    }
    if s.menu.is_some() && ev.key == rune::Key::Escape {
        s.menu = None;
        return true;
    }
    // Escape leaves Settings when nothing over them takes the key (a sheet has its own).
    if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && s.settings.is_some() && s.pairing.is_none() && !s.new_open && !s.shortcuts_open && !s.auto_open && s.viewing.is_none() && s.popup_menu.is_none() {
        crate::settings::close(s);
        return true;
    }
    // Escape closes the agent panel when nothing over it takes the key.
    if ev.key == rune::Key::Escape && ev.mods == rune::Mods::default() && s.agent_visible() && !s.new_open && s.settings.is_none() && !s.shortcuts_open && !s.auto_open && s.viewing.is_none() && s.popup_menu.is_none() {
        s.close_agent();
        return true;
    }
    // In a message being written those keys move the caret to its ends, as in any text field.
    let writing = s.prompt.focused && !s.prompt.text.is_empty();
    for cmd in KEYED {
        if matches!(cmd, Cmd::ScrollTop | Cmd::ScrollBottom | Cmd::PrevMessage | Cmd::NextMessage) && writing {
            continue;
        }
        // ⌘W stays the window's unless there is a tab to close; F2 and the rest only do
        // something where they can.
        if matches!(cmd, Cmd::CloseTab | Cmd::NewTab | Cmd::RenameSession | Cmd::PrevMessage | Cmd::NextMessage | Cmd::FocusComposer | Cmd::Model | Cmd::Pin | Cmd::AlwaysAllow | Cmd::QuickOpen | Cmd::SearchFiles | Cmd::GoToLine) && !available(s, cmd) {
            continue;
        }
        if cmd != Cmd::Send && matches(look, cmd, ev, tx) {
            run(s, cmd, tx);
            return true;
        }
    }
    for n in 1..=9 {
        if matches(look, Cmd::Jump(n), ev, tx) {
            run(s, Cmd::Jump(n), tx);
            return true;
        }
    }
    false
}

/// Do `cmd`.
pub fn run(s: &mut App, cmd: Cmd, tx: &mut Tx) {
    let session = s.current().cloned();
    match cmd {
        Cmd::NewSession => s.open_new_session(false),
        Cmd::QuickTask => s.open_new_session(true),
        Cmd::Send => s.send_prompt(),
        Cmd::Attach => {
            if session.as_ref().is_some_and(|x| !x.state.is_terminal()) {
                pick_files(tx);
            }
        }
        Cmd::Dictate => {
            if s.describing() || session.as_ref().is_some_and(|x| !x.state.is_terminal()) {
                s.mic_press();
            }
        }
        Cmd::Stop => {
            if let Some(x) = session.filter(|x| matches!(x.state, agenthost_proto::SessionState::Running | agenthost_proto::SessionState::WaitingApproval)) {
                s.act("Stop the turn", m::SESSION_CANCEL, json!({"session_id": x.session_id}), Refresh::None);
            }
        }
        Cmd::Approve | Cmd::Deny => {
            if let Some(a) = s.current_approval().map(|a| a.approval_id.clone()) {
                s.respond(&a, cmd == Cmd::Approve);
            } else if !s.approvals.is_empty() {
                s.notice = Some(format!("No request is waiting in this session. {} goes to the next one.", label(s.look, Cmd::NextApproval)));
            }
        }
        Cmd::NextApproval => {
            let cur = session.map(|x| x.session_id);
            let mut ids: Vec<String> = vec![];
            for a in &s.approvals {
                if !ids.contains(&a.session_id) {
                    ids.push(a.session_id.clone());
                }
            }
            let next = match cur.and_then(|c| ids.iter().position(|i| *i == c)) {
                Some(i) => ids.get((i + 1) % ids.len()).cloned(),
                None => ids.first().cloned(),
            };
            match next {
                Some(id) => {
                    s.close_overlays();
                    s.open_session(&id);
                    tx.scroll_into_view("approval-card");
                }
                None => s.notice = Some("Nothing is waiting for your approval.".into()),
            }
        }
        Cmd::PrevSession | Cmd::NextSession => {
            let order = s.sidebar_order();
            if order.is_empty() {
                return;
            }
            let i = session.and_then(|x| order.iter().position(|o| *o == x.session_id));
            let n = order.len();
            let j = match (i, cmd == Cmd::NextSession) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(i), true) => (i + 1).min(n - 1),
                (Some(i), false) => i.saturating_sub(1),
            };
            let id = order[j].clone();
            s.open_session(&id);
            tx.settle();
        }
        // In the New Session sheet the numbers are its workspaces'.
        Cmd::Jump(n) if s.new_open => s.start_in_workspace_at(n),
        Cmd::Jump(n) => {
            if let Some(id) = s.numbered().get(n as usize - 1).cloned() {
                s.close_overlays();
                s.open_session(&id);
                tx.settle();
            }
        }
        Cmd::Search => {
            if s.panel_shown() == Some(PanelTab::Files)
                && !s.search.focused
                && s.browse.open().is_some_and(|f| f.has_text_lines())
            {
                s.open_file_find(tx);
            } else {
                s.close_overlays();
                s.open_search();
            }
        }
        Cmd::QuickOpen => {
            if s.browse.quick_open.open {
                s.close_quick_open();
            } else {
                s.open_quick_open(tx);
            }
        }
        Cmd::SearchFiles => {
            if s.files_available() {
                s.close_overlays();
                s.open_file_search(tx);
            }
        }
        Cmd::GoToLine => {
            if s.files_available() && s.browse.open().is_some_and(|f| f.has_text_lines()) {
                s.open_goto_line(tx);
            }
        }
        Cmd::ToggleSidebar => s.sidebar_open = !s.sidebar_open,
        // Their own key leaves Settings too, as it does the search field.
        Cmd::Settings if s.settings.is_some() => crate::settings::close(s),
        Cmd::Settings => s.open_settings(Tab::General),
        Cmd::ToggleSide => {
            if session.is_some_and(|x| s.has_side(&x.session_id)) {
                // The agent panel stands in for the right panel: the toggle brings the side back.
                if s.agent_visible() {
                    s.close_agent();
                    s.show_panel(PanelTab::Side);
                } else if s.side_visible() {
                    s.panel_open = false;
                } else {
                    s.show_panel(PanelTab::Side);
                }
            }
        }
        Cmd::TogglePinned => {
            if session.is_some_and(|x| s.has_message_pins(&x.session_id)) {
                if s.agent_visible() {
                    s.close_agent();
                    s.show_panel(PanelTab::Pinned);
                } else if s.panel_shown() == Some(PanelTab::Pinned) {
                    s.panel_open = false;
                } else {
                    s.show_panel(PanelTab::Pinned);
                }
            }
        }
        Cmd::ToggleChanges | Cmd::ToggleFiles => {
            let (tab, ok) = if cmd == Cmd::ToggleChanges { (PanelTab::Changes, s.changes_available()) } else { (PanelTab::Files, s.files_available()) };
            if ok {
                if s.toggle_files_tab(tab) {
                    s.close_overlays();
                }
            } else if !matches!(s.screen, Screen::Session(_)) {
                s.notice = Some("Open a session to see its changes and files.".into());
            } else if s.info.as_ref().is_some_and(|i| i.protocol_version < 11) {
                s.notice = Some("This host is too old to show a session's changes and files.".into());
            } else if tab == PanelTab::Changes {
                s.notice = Some("This session has no branch of its own to compare.".into());
            }
        }
        Cmd::ToggleTerminal => {
            if !s.terminal_allowed() {
                s.notice = Some(if s.admin { "This host is too old for terminals." } else { "A terminal opens in the app on the host's own computer." }.into());
            } else if s.toggle_terminal() {
                s.close_overlays();
                // Now if a terminal is there; else when its shell has started.
                s.terms.focus_wanted = true;
                tx.focus("term-view", false);
            } else {
                s.terms.focus_wanted = false;
            }
        }
        Cmd::ToggleBrowser => {
            if !s.browser_allowed() {
                s.notice = Some(if s.admin { "This host is too old for the browser." } else { "The browser opens in the app on the host's own computer." }.into());
            } else if s.toggle_browser() {
                s.close_overlays();
                tx.focus("browser-view", false);
            }
        }
        Cmd::Archive => {
            if let Some(x) = session.filter(|x| x.archived_at.is_none()) {
                s.archive(&x.session_id);
            }
        }
        Cmd::ForkSession => {
            if let Some(x) = session.filter(|x| s.can_fork(x)) {
                s.request_fork(&x.session_id, None);
            }
        }
        Cmd::HandoffSession => {
            if session.is_some_and(|x| s.can_handoff(&x)) {
                s.close_overlays();
                s.menu = Some(Menu::Handoff);
            }
        }
        Cmd::ShowFolder => {
            if let Some(p) = session.and_then(|x| s.workspace(&x.workspace_id).map(|w| w.path.clone())) {
                s.reveal(&p);
            }
        }
        Cmd::RenameSession => s.start_session_rename(),
        Cmd::ScrollTop | Cmd::ScrollBottom => {
            if matches!(s.screen, Screen::Session(_)) {
                s.scroll_transcript(cmd == Cmd::ScrollTop, tx);
            }
        }
        Cmd::CopyBranch => {
            if let Some(b) = session.and_then(|x| x.worktree).map(|w| w.branch) {
                copy_branch(s, &b, tx);
            }
        }
        Cmd::Shortcuts => {
            s.close_overlays();
            s.shortcuts_open = true;
        }
        Cmd::MainMenu => s.menu = if s.menu == Some(Menu::Main) { None } else { Some(Menu::Main) },
        Cmd::PairPhone => {
            s.open_settings(Tab::Devices);
            if s.pairing.is_none() {
                s.call(Tag::PairStart, m::DEVICE_PAIR_START, json!({}));
            }
        }
        Cmd::PairRemoteHost => {
            s.open_settings(Tab::General);
            s.start_remote_pair();
        }
        Cmd::CheckHost => {
            s.open_settings(Tab::General);
            s.call(Tag::HostInfo, m::HOST_CHECK, json!({}));
        }
        Cmd::Quit => tx.quit(),
        Cmd::Palette => {
            if s.palette.open {
                s.close_palette();
            } else {
                s.open_palette();
                tx.focus_when_shown("palette-input", false);
            }
        }
        Cmd::Pin => {
            if let Some(x) = session.filter(|x| x.archived_at.is_none()) {
                s.set_pinned(&x.session_id, x.pinned_at.is_none());
            }
        }
        Cmd::AlwaysAllow => {
            if let Some(a) = s.current_approval().map(|a| a.approval_id.clone()) {
                s.approve_and_stop_asking(&a);
            }
        }
        Cmd::Automations => {
            s.close_overlays();
            s.open_automations();
        }
        Cmd::Home => {
            s.close_overlays();
            s.open_home();
        }
        Cmd::NewAutomation => {
            s.close_overlays();
            s.open_automations();
            s.new_automation();
        }
        Cmd::Notes => {
            s.close_overlays();
            s.open_notes();
        }
        Cmd::NewNote => {
            s.close_overlays();
            s.open_notes();
            s.new_note(None);
        }
        Cmd::Memory => {
            s.close_overlays();
            s.open_memory(None);
        }
        Cmd::Model => {
            s.toggle_model_menu();
            if s.menu.is_some() {
                tx.focus_when_shown("model-popover", true);
            }
        }
        Cmd::NextPanelTab | Cmd::PrevPanelTab => {
            let tabs = crate::panel::tabs(s);
            if tabs.is_empty() || s.settings.is_some() {
                return;
            }
            let n = tabs.len();
            let to = match s.panel_shown().and_then(|t| tabs.iter().position(|x| *x == t)) {
                Some(i) if cmd == Cmd::NextPanelTab => tabs[(i + 1) % n],
                Some(i) => tabs[(i + n - 1) % n],
                // Hidden: back to the tab it was on.
                None => tabs.iter().copied().find(|t| *t == s.panel_tab).unwrap_or(tabs[0]),
            };
            match to {
                PanelTab::Terminal if s.panel_shown() != Some(PanelTab::Terminal) => run(s, Cmd::ToggleTerminal, tx),
                PanelTab::Browser if s.panel_shown() != Some(PanelTab::Browser) => run(s, Cmd::ToggleBrowser, tx),
                PanelTab::Changes | PanelTab::Files if s.panel_shown() != Some(to) => {
                    s.toggle_files_tab(to);
                }
                _ => s.show_panel(to),
            }
        }
        Cmd::HidePanel => s.hide_panel(),
        Cmd::NewTab => match s.panel_shown() {
            Some(PanelTab::Browser) if s.browser_allowed() => s.browser_new_tab(None),
            _ if s.terminal_allowed() => {
                if s.panel_shown() != Some(PanelTab::Terminal) {
                    s.show_panel(PanelTab::Terminal);
                }
                s.open_terminal();
                s.terms.focus_wanted = true;
            }
            _ => {}
        },
        Cmd::CloseTab => match s.panel_shown() {
            Some(PanelTab::Terminal) => {
                if let Some(id) = s.terms.current().map(|t| t.info.terminal_id.clone()) {
                    s.close_terminal(&id);
                }
            }
            Some(PanelTab::Browser) => {
                if let Some(id) = s.browser_tab().map(|t| t.tab_id.clone()) {
                    s.close_browser_tab(&id);
                }
            }
            Some(PanelTab::Files) => s.close_active_file_tab(),
            _ => {}
        },
        Cmd::FocusComposer => {
            s.close_overlays();
            s.msg_sel = None;
            s.prompt.focused = true;
            tx.focus_when_shown("prompt", false);
        }
        Cmd::PrevMessage | Cmd::NextMessage => crate::session::move_message(s, cmd == Cmd::NextMessage, tx),
    }
    if s.screen == Screen::Home && matches!(cmd, Cmd::Send) {
        s.menu = None;
    }
}

/// Put a branch name on the clipboard and say so.
pub fn copy_branch(s: &mut App, branch: &str, tx: &mut Tx) {
    tx.copy(branch.to_string());
    s.notice = Some("Copied branch name".into());
}

/// The file picker for attachments.
pub fn pick_files(tx: &mut Tx) {
    let options = rune::FileDialogOptions { title: "Attach a file".into(), ..Default::default() };
    tx.open_file(options, |s: &mut App, result, _| match result {
        Ok(Some(p)) => s.attach(&[p]),
        Ok(None) => {}
        Err(e) => s.error = Some(format!("Could not open the file picker: {e}")),
    });
}

type Action = fn(&mut App, &mut Tx);

/// The macOS menu bar's items: title, menu (None = the app menu), key equivalent, action.
/// `None` titles are separators.
pub fn menu_table() -> Vec<(Option<&'static str>, Option<&'static str>, Option<&'static str>, Action)> {
    fn noop(_: &mut App, _: &mut Tx) {}
    vec![
        (Some("Settings…"), None, Some("cmd+comma"), |s, tx| run(s, Cmd::Settings, tx)),
        (Some("Pair iPhone…"), None, None, |s, tx| run(s, Cmd::PairPhone, tx)),
        (Some("Pair with a Remote Host…"), None, None, |s, tx| run(s, Cmd::PairRemoteHost, tx)),
        (Some("Check Host"), None, None, |s, tx| run(s, Cmd::CheckHost, tx)),
        (Some("New Session…"), Some("File"), Some("cmd+n"), |s, tx| run(s, Cmd::NewSession, tx)),
        (Some("New Quick Task…"), Some("File"), Some("cmd+shift+n"), |s, tx| run(s, Cmd::QuickTask, tx)),
        (Some("Send"), Some("Session"), Some("enter"), |s, tx| run(s, Cmd::Send, tx)),
        (Some("Attach Files…"), Some("Session"), Some("cmd+shift+a"), |s, tx| run(s, Cmd::Attach, tx)),
        (Some("Start Dictation"), Some("Session"), Some("cmd+shift+d"), |s, tx| run(s, Cmd::Dictate, tx)),
        (Some("Stop Turn"), Some("Session"), Some("cmd+period"), |s, tx| run(s, Cmd::Stop, tx)),
        (None, Some("Session"), None, noop),
        (Some("Approve Request"), Some("Session"), Some("alt+cmd+a"), |s, tx| run(s, Cmd::Approve, tx)),
        (Some("Deny Request"), Some("Session"), Some("alt+cmd+d"), |s, tx| run(s, Cmd::Deny, tx)),
        (Some("Go to Next Waiting Approval"), Some("Session"), Some("cmd+j"), |s, tx| run(s, Cmd::NextApproval, tx)),
        (None, Some("Session"), None, noop),
        (Some("Previous Session"), Some("Session"), Some("alt+cmd+up"), |s, tx| run(s, Cmd::PrevSession, tx)),
        (Some("Next Session"), Some("Session"), Some("alt+cmd+down"), |s, tx| run(s, Cmd::NextSession, tx)),
        (Some("Go to Session 1"), Some("Session"), Some("cmd+1"), |s, tx| run(s, Cmd::Jump(1), tx)),
        (Some("Go to Session 2"), Some("Session"), Some("cmd+2"), |s, tx| run(s, Cmd::Jump(2), tx)),
        (Some("Go to Session 3"), Some("Session"), Some("cmd+3"), |s, tx| run(s, Cmd::Jump(3), tx)),
        (Some("Go to Session 4"), Some("Session"), Some("cmd+4"), |s, tx| run(s, Cmd::Jump(4), tx)),
        (Some("Go to Session 5"), Some("Session"), Some("cmd+5"), |s, tx| run(s, Cmd::Jump(5), tx)),
        (Some("Go to Session 6"), Some("Session"), Some("cmd+6"), |s, tx| run(s, Cmd::Jump(6), tx)),
        (Some("Go to Session 7"), Some("Session"), Some("cmd+7"), |s, tx| run(s, Cmd::Jump(7), tx)),
        (Some("Go to Session 8"), Some("Session"), Some("cmd+8"), |s, tx| run(s, Cmd::Jump(8), tx)),
        (Some("Go to Session 9"), Some("Session"), Some("cmd+9"), |s, tx| run(s, Cmd::Jump(9), tx)),
        (None, Some("Session"), None, noop),
        (Some("Rename Session…"), Some("Session"), Some("f2"), |s, tx| run(s, Cmd::RenameSession, tx)),
        (Some("Fork Session"), Some("Session"), Some("shift+cmd+f"), |s, tx| run(s, Cmd::ForkSession, tx)),
        (Some("Continue With Another Agent…"), Some("Session"), None, |s, tx| run(s, Cmd::HandoffSession, tx)),
        (Some("Pin or Unpin Session"), Some("Session"), Some("ctrl+cmd+p"), |s, tx| run(s, Cmd::Pin, tx)),
        (Some("Copy Branch Name"), Some("Session"), None, |s, tx| run(s, Cmd::CopyBranch, tx)),
        (Some("Show Session Folder in Finder"), Some("Session"), Some("alt+cmd+r"), |s, tx| run(s, Cmd::ShowFolder, tx)),
        (Some("Archive Session"), Some("Session"), Some("ctrl+cmd+a"), |s, tx| run(s, Cmd::Archive, tx)),
        (Some("Command Palette…"), Some("View"), Some("cmd+k"), |s, tx| run(s, Cmd::Palette, tx)),
        (None, Some("View"), None, noop),
        (Some("Home"), Some("View"), None, |s, tx| run(s, Cmd::Home, tx)),
        (Some("Automations"), Some("View"), None, |s, tx| run(s, Cmd::Automations, tx)),
        (Some("Notes"), Some("View"), Some("shift+cmd+o"), |s, tx| run(s, Cmd::Notes, tx)),
        (Some("Memory"), Some("View"), None, |s, tx| run(s, Cmd::Memory, tx)),
        (Some("Archived Sessions…"), Some("View"), None, |s, _| s.open_settings(Tab::Archived)),
        (Some("Toggle Sidebar"), Some("View"), Some("ctrl+cmd+s"), |s, tx| run(s, Cmd::ToggleSidebar, tx)),
        (Some("Toggle Side Questions"), Some("View"), Some("alt+cmd+i"), |s, tx| run(s, Cmd::ToggleSide, tx)),
        (Some("Toggle Terminal"), Some("View"), Some("ctrl+`"), |s, tx| run(s, Cmd::ToggleTerminal, tx)),
        (Some("Toggle Browser"), Some("View"), Some("shift+cmd+b"), |s, tx| run(s, Cmd::ToggleBrowser, tx)),
        (Some("Toggle Changes"), Some("View"), Some("shift+cmd+g"), |s, tx| run(s, Cmd::ToggleChanges, tx)),
        (Some("Toggle Files"), Some("View"), Some("shift+cmd+e"), |s, tx| run(s, Cmd::ToggleFiles, tx)),
        (Some("Quick Open File…"), Some("View"), Some("cmd+p"), |s, tx| run(s, Cmd::QuickOpen, tx)),
        (Some("Search in Files"), Some("View"), Some("alt+cmd+f"), |s, tx| run(s, Cmd::SearchFiles, tx)),
        (Some("Go to Line…"), Some("View"), Some("ctrl+g"), |s, tx| run(s, Cmd::GoToLine, tx)),
        (Some("Find Session"), Some("View"), Some("cmd+f"), |s, tx| run(s, Cmd::Search, tx)),
        (None, Some("View"), None, noop),
        (Some("Scroll to Top"), Some("View"), Some("cmd+up"), |s, tx| run(s, Cmd::ScrollTop, tx)),
        (Some("Scroll to Bottom"), Some("View"), Some("cmd+down"), |s, tx| run(s, Cmd::ScrollBottom, tx)),
        (Some("Keyboard Shortcuts"), Some("Help"), Some("cmd+/"), |s, tx| run(s, Cmd::Shortcuts, tx)),
    ]
}

/// The macOS menu bar: the app menu, File, Session and View, with every shortcut. Key
/// equivalents go to the window first (`keys_first`), so text fields keep theirs and `on_key`
/// runs the same action; picking an item runs it directly.
pub fn menu_bar() -> Vec<MenuItem<App>> {
    menu_table()
        .into_iter()
        .map(|(title, menu, keys, action)| {
            let mut i = match title {
                Some(t) => MenuItem::new(t, action).id(t).keys_first(),
                None => MenuItem::separator(),
            };
            if let Some(menu) = menu {
                i = i.menu(menu);
            }
            if let Some(k) = keys.and_then(|k| k.parse().ok()) {
                i = i.key_equivalent(k);
            }
            i
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_parses_in_both_looks() {
        for look in [Look::Mac, Look::Gnome] {
            let mut cmds: Vec<Cmd> = KEYED.to_vec();
            cmds.extend((1..=9).map(Cmd::Jump));
            for cmd in cmds {
                if let Some(c) = chord(look, cmd) {
                    assert!(Chord::parse(&c).is_ok(), "{look:?} {cmd:?}: {c}");
                    assert!(!label(look, cmd).is_empty(), "{look:?} {cmd:?} has keys but no label");
                }
            }
        }
        for (title, _, keys, _) in menu_table() {
            if let Some(k) = keys {
                assert!(k.parse::<rune::Shortcut>().is_ok(), "menu item {title:?}: {k}");
            }
        }
        assert_eq!(menu_bar().len(), menu_table().len());
    }

    #[test]
    fn approve_and_deny_keys_follow_the_look() {
        assert_eq!(label(Look::Mac, Cmd::Approve), "⌥⌘A");
        assert_eq!(label(Look::Gnome, Cmd::Approve), "Alt+A");
        assert_eq!(label(Look::Mac, Cmd::Jump(3)), "⌘3");
        assert_eq!(label(Look::Gnome, Cmd::Jump(3)), "Alt+3");
        assert_eq!(chord(Look::Gnome, Cmd::ToggleSidebar).as_deref(), Some("f9"));
        assert_eq!(label(Look::Mac, Cmd::Archive), "⌃⌘A");
        assert_eq!(label(Look::Gnome, Cmd::Archive), "Ctrl+Alt+A");
        assert_eq!(label(Look::Mac, Cmd::ToggleSide), "⌥⌘I");
        assert_eq!(chord(Look::Gnome, Cmd::ToggleSide).as_deref(), Some("shift+f9"));
    }

    #[test]
    fn no_end_session_anywhere() {
        // Archive replaced End Session: no menu item says it.
        assert!(menu_table().iter().all(|(t, ..)| !t.is_some_and(|t| t.contains("End Session"))));
    }
}
