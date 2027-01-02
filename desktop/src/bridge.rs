//! The link between the UI thread and the host: a background thread with a
//! tokio runtime owns the protocol client. The UI sends [`ToHost`] commands;
//! replies and notifications come back as [`FromHost`] and wake the window.

use agenthost_client::remote::{self, Closed, DeviceState};
use agenthost_client::Client;
use agenthost_proto::jsonrpc::{Notification, RpcError};
use agenthost_proto::methods::{self as m, Capability};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

/// What a reply is for, so the UI knows where it goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    HostInfo,
    /// `model_gateway.list`.
    ModelGateways,
    /// `agent.login_start`: the sign-in, with its page.
    AgentLogin,
    /// `agent.login_code`.
    AgentLoginCode,
    Workspaces,
    Sessions,
    Connectors,
    /// `skill.list`: the skills installed on the host's computer.
    Skills,
    /// `skill.read` for this skill: what approving it would hand to agents.
    SkillContents(String),
    /// `skill.list` for this workspace: the project's own skills.
    ProjectSkills(String),
    Devices,
    Approvals,
    /// `decision.list` (protocol 37): structured untrusted agent forks.
    Decisions,
    /// `review_pin.list` for a session (protocol 37).
    ReviewPins(String),
    /// `review_pin.add` / `review_pin.update` for a session.
    ReviewPinSaved(String),
    /// `review_pin.apply` for a session.
    ReviewPinApplied(String),
    /// `message_pin.list` for a session (protocol 39).
    MessagePins(String),
    /// `message_pin.add` / `message_pin.update` for a session (protocol 39).
    MessagePinSaved(String),
    PairStart,
    SessionCreated,
    /// `session.fork_preview` for this session (and optional cursor): decides whether
    /// to ask the user how to handle uncommitted changes or checkpoint files.
    ForkPreview { session: String, cursor_id: Option<String> },
    /// `session.fork`: answered with the new forked session.
    SessionForked,
    /// `session.archive` for this session, which already left the list.
    Archive(String),
    /// `connector.add`: opens sign-in straight away if the server needs it.
    ConnectorAdded,
    /// `connector.sign_in` for this connector: open the returned URL.
    SignIn(String),
    /// A user action whose failure should be shown; on success, refresh this list.
    Action { what: String, refresh: Refresh },
    Subscribed(String),
    /// `voice.status` or `voice.download`.
    Voice,
    /// `host.update_status`, `host.update_check`, or `host.update_apply`.
    HostUpdate,
    /// `project.browse` with no path: the project folders.
    ProjectRoots,
    /// `screen.status`, `screen.set_policy` or `screen.stop`: answered with the status.
    Screen,
    /// `session.list` with `archived: true`.
    Archived,
    /// `session.side_ask` in this session: the reply names the side conversation.
    SideAsked(String),
    /// A call answered with the updated session (`session.set_config`).
    SessionUpdated,
    /// `session.set_approval_mode` for this session: the first Run everything on a host is
    /// answered "confirm first".
    ApprovalMode(String),
    /// `connector.search` for this query.
    ConnectorSearch(String),
    /// `connector.update` renaming this connector: errors show by the name field.
    Rename(String),
    /// `session.rename` of this session: the reply is the session; errors are toasts and
    /// the header's field stays open.
    SessionRenamed(String),
    /// `builtin.list`: the host's own tools and whether each asks first.
    Builtins,
    /// `builtin.set_policy`, answered with the updated list. `announce` names the tool
    /// "Approve and Don't Ask Again" just set, for its toast.
    BuiltinSet { announce: Option<String> },
    /// `builtin.set_policy` for one of `run_command`'s prefixes ("gh pr edit"). `announce`
    /// names the prefix when a toast should say it now runs without asking.
    CommandSet { announce: Option<Vec<String>> },
    /// `session.prompt` of this prompt in this session: the pending bubble goes when the
    /// host records it, or back into the composer if it refuses.
    Prompt { session: String, prompt_id: String },
    /// `session.prompt_remove` of a message that was waiting for the agent. `edit`: its
    /// words, to put back in the composer once the host has taken it out of the queue.
    PromptRemoved { session: String, edit: Option<String> },
    /// `session.edit_preview` before rewinding and replacing a sent prompt.
    EditPreview {
        session: String,
        prompt_seq: i64,
        prompt_id: String,
        text: String,
        attachments: Vec<agenthost_proto::Attachment>,
    },
    /// `session.edit_prompt`: answered with the replacement prompt's result.
    PromptEdited {
        session: String,
        prompt_seq: i64,
        text: String,
        attachments: Vec<agenthost_proto::Attachment>,
    },
    /// `automation.list`.
    Automations,
    /// `automation.create` or `automation.update` from the editor: errors show in it.
    AutomationSaved,
    /// A quick `automation.update` (on/off, a new webhook URL): answered with the automation.
    AutomationUpdated { what: String },
    /// `automation.runs` of this automation.
    AutomationRuns(String),
    /// `automation.run_now` of this automation: answered with the run.
    AutomationRan(String),
    /// `automation.check_schedule` of this cron expression.
    ScheduleCheck(String),
    /// `note.list`.
    Notes,
    /// `note.create` (of the new note begun `new_gen`-th) or a text `note.update` from the
    /// Notes editor: answered with the note.
    NoteSaved { new_gen: Option<u64> },
    /// A quick `note.update` (Done, Reopen) or `note.delete`: errors show; the list reloads.
    NoteAction { what: String },
    /// `session.create` from a note: the new session's composer gets the note's text.
    SessionFromNote(String),
    /// `session.create` for an automation described in words: the new session is sent this.
    SessionForAutomation(String),
    /// `terminal.list`.
    Terminals,
    /// `session.changes` of this session.
    Changes(String),
    /// `session.files` of this session.
    Files(String),
    /// `session.file_read` of this path in this session.
    FileRead { session: String, path: String },
    /// `session.file_search` of this session (protocol 40); `gen` drops stale replies.
    FileSearch { session: String, gen: u64 },
    /// `terminal.open`: answered with the new terminal.
    TerminalOpened,
    /// `terminal.attach` to this terminal: its output follows as notifications.
    TerminalAttached(String),
    /// `browser.list`.
    Browsers,
    /// `browser.open`: answered with the new tab.
    BrowserOpened,
    /// `browser.attach` to this tab: its frames follow as notifications.
    BrowserAttached(String),
    /// `browser.selection`: the page's selected text, to copy.
    BrowserCopied,
    /// `workspace.update` adding a site the browser asked about: answered with the workspace.
    BrowserSiteAllowed { workspace_id: String, host: String },
    /// A workspace memory call (protocol 19).
    Memory(crate::memory::MemTag),
    /// `stats.get`, the n-th asked: Home's numbers.
    Stats(u64),
    /// `usage.get`, the n-th asked: Settings -> Usage report (protocol 31).
    Usage(u64),
    /// `usage.session`, the n-th asked for a session id (protocol 31).
    UsageSession(u64, String),
    /// Housekeeping whose answer doesn't matter.
    Quiet,
}

/// A host this app just started is looked for this often, this many times (2 s in all),
/// before the usual slower retry: it is usually listening within a few tenths of a second.
const STARTING_RETRY: Duration = Duration::from_millis(100);
const STARTING_TRIES: u32 = 20;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refresh {
    None,
    Workspaces,
    Connectors,
    Skills,
    Devices,
    Approvals,
    Decisions,
    HostInfo,
    ProjectRoots,
    Archived,
    Automations,
    Notes,
    Usage,
    /// `model_gateway.list`, and `host.info` (a gateway can make an agent ready).
    ModelGateways,
}

pub enum ToHost {
    Call { tag: Tag, method: &'static str, params: Value },
    /// Send a file from disk; answered by [`FromHost::Uploaded`].
    Upload { local_id: u64, path: PathBuf },
    /// Send bytes (a pasted image); answered by [`FromHost::Uploaded`].
    UploadBytes { local_id: u64, name: String, mime: String, data: Vec<u8> },
    /// Fetch an image sent with a prompt; answered by [`FromHost::AttachmentRead`].
    ReadAttachment { session_id: String, attachment_id: String },
    /// Fetch raw bytes of a session file via chunked `session.file_read_bytes` (protocol 40).
    /// When `save_to` is `Some(dir)`, writes the file there and returns `SessionFileDownloaded`.
    ReadSessionFileBytes { session_id: String, path: String, max_bytes: Option<usize>, save_to: Option<PathBuf> },
    /// Fetch a file an agent sent and save it in `dir` (`attachment.read`, a piece at a
    /// time); answered by [`FromHost::DownloadProgress`] as it comes, then
    /// [`FromHost::Downloaded`].
    Download { session_id: String, attachment: agenthost_proto::Attachment, dir: PathBuf },
    /// Transcribe a WAV recording; answered by [`FromHost::Transcribed`].
    Transcribe { wav: Vec<u8> },
    /// Live dictation, sent in order; answered by [`FromHost::LiveText`].
    Live(Live),
    /// A terminal's keystrokes, size and acknowledgements, sent in order.
    Term(TermCmd),
    /// A browser tab's clicks, keys, size and frame acknowledgements, sent in order.
    Browser(BrowserCmd),
    /// Pair with a remote host using the QR payload from `agenthost device
    /// pair` on it; answered by [`FromHost::PairCode`] then
    /// [`FromHost::PairResult`], both carrying `attempt` back so answers to
    /// an attempt the form has moved on from are told apart. Ends any
    /// earlier attempt.
    PairRemote { attempt: u64, payload: String, name: String },
    /// Give up the pairing under way (the form was closed).
    CancelPair,
    /// Connect to the paired remote host in this state file (created by
    /// pairing) instead of the local socket.
    UseRemote(PathBuf),
    /// Connect back to the local host's socket.
    UseLocal,
    /// Check GitHub Releases for a newer signed desktop app build.
    CheckDesktopUpdate,
    /// Download, verify, install/stage, and relaunch the desktop app.
    ApplyDesktopUpdate,
}

/// Traffic for one of the host's terminals. Sent one after another, never side by side:
/// keys must arrive in the order they were typed.
#[derive(Debug, Clone, PartialEq)]
pub enum TermCmd {
    Input { id: String, data: Vec<u8> },
    Resize { id: String, cols: u16, rows: u16 },
    /// Output up to `offset` is on screen: the host may send more.
    Ack { id: String, offset: u64 },
}

/// Traffic for one of the host's browser tabs, sent one after another: a click's press
/// must not overtake the move before it. Moves, sizes and acknowledgements waiting behind
/// another request go as the newest only.
#[derive(Debug, Clone, PartialEq)]
pub enum BrowserCmd {
    Input { tab: String, input: agenthost_proto::BrowserInput },
    Resize { tab: String, width: u32, height: u32, scale: f32 },
    /// Frames up to `frame` are drawn: the host may send more.
    Ack { tab: String, frame: u64 },
}

impl BrowserCmd {
    /// Whether `next` makes this one pointless: a newer move, size or acknowledgement.
    fn superseded_by(&self, next: &BrowserCmd) -> bool {
        use agenthost_proto::{BrowserInput as I, BrowserPointer as P};
        match (self, next) {
            (BrowserCmd::Input { tab: a, input: I::Mouse { phase: P::Move, .. } }, BrowserCmd::Input { tab: b, input: I::Mouse { phase: P::Move, .. } }) => a == b,
            (BrowserCmd::Resize { tab: a, .. }, BrowserCmd::Resize { tab: b, .. }) => a == b,
            (BrowserCmd::Ack { tab: a, .. }, BrowserCmd::Ack { tab: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// One live dictation (`gen`) as it happens: audio is mono 16-bit PCM bytes.
pub enum Live {
    Begin { gen: u64, sample_rate: u32 },
    Audio { gen: u64, pcm: Vec<u8> },
    Finish { gen: u64, pcm: Vec<u8>, cancel: bool },
}

impl Live {
    fn gen(&self) -> u64 {
        match self {
            Live::Begin { gen, .. } | Live::Audio { gen, .. } | Live::Finish { gen, .. } => *gen,
        }
    }
}

pub enum FromHost {
    Connected {
        /// Whether this connection may manage the host (the local socket can,
        /// a paired device cannot: it gets sessions and approvals, not policy).
        admin: bool,
        /// The paired host's name when connected through the relay.
        remote: Option<String>,
    },
    Disconnected(String),
    /// The host was not running and the app started it.
    StartedHost,
    /// A paired remote host exists to connect to (its name), or none does.
    /// Sent once when the bridge starts.
    RemotePaired(Option<String>),
    /// Which host the bridge is trying to reach from now on: the paired one
    /// through the relay (`remote`), or this computer's. Sent when the bridge
    /// starts and at every switch (`switched`), before the first connect
    /// there, so the UI knows where it stands even while that host is down.
    Link { remote: bool, switched: bool },
    /// The 6-digit code to compare with the one shown on the host, while
    /// pairing with it.
    PairCode { attempt: u64, code: String },
    /// Pairing finished: the new device's keys (not saved anywhere yet), or
    /// why it failed.
    PairResult { attempt: u64, result: Result<DeviceState, String> },
    Reply { tag: Tag, result: Result<Value, RpcError> },
    Note(Notification),
    Uploaded { local_id: u64, result: Result<agenthost_proto::Attachment, String> },
    AttachmentRead { attachment_id: String, result: Result<Vec<u8>, String> },
    /// Raw bytes of a session file read via `session.file_read_bytes`.
    SessionFileBytes { session_id: String, path: String, result: Result<(String, u64, Vec<u8>), String> },
    /// A session file fetched and saved to disk for external opening.
    SessionFileDownloaded { session_id: String, path: String, result: Result<PathBuf, String> },
    /// `done` of a download's `size` bytes are in.
    DownloadProgress { attachment_id: String, done: u64, size: u64 },
    /// Where a download was saved, or why it wasn't.
    Downloaded { attachment_id: String, result: Result<PathBuf, String> },
    Transcribed(Result<String, String>),
    /// Everything heard so far in dictation `gen`; `done` with the final text.
    LiveText { gen: u64, done: bool, result: Result<String, String> },
    /// Desktop self-updater status changed (independent of any host connection).
    DesktopUpdate(crate::updater::DesktopUpdateStatus),
    /// Desktop update has spawned its relaunch helper and the current process should exit.
    DesktopRelaunchReady,
}

pub struct Bridge {
    tx: mpsc::UnboundedSender<ToHost>,
    pub rx: std_mpsc::Receiver<FromHost>,
}

impl Bridge {
    pub fn call(&self, tag: Tag, method: &'static str, params: Value) {
        let _ = self.tx.send(ToHost::Call { tag, method, params });
    }
    pub fn send(&self, cmd: ToHost) {
        let _ = self.tx.send(cmd);
    }

    /// A bridge with no host behind it: tests hand the app replies through the sender, as
    /// the real one does, so they arrive in `poll`.
    #[cfg(test)]
    pub fn fake() -> (Bridge, std_mpsc::Sender<FromHost>, mpsc::UnboundedReceiver<ToHost>) {
        let (tx, to_host) = mpsc::unbounded_channel();
        let (from_host, rx) = std_mpsc::channel();
        (Bridge { tx, rx }, from_host, to_host)
    }
}

pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("AGENTHOST_SOCKET") {
        return PathBuf::from(p);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    if cfg!(target_os = "macos") {
        return PathBuf::from(format!("{home}/Library/Application Support/agenthost/host.sock"));
    }
    if let Ok(x) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(x).join("agenthost");
        if p.as_os_str().len() < 40 {
            return p.join("host.sock");
        }
    }
    let uid = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1).map(str::to_string)))
        .unwrap_or_else(|| "0".into());
    PathBuf::from(format!("/tmp/agenthost-{uid}/host.sock"))
}

// ---------------------------------------------------------------------------
// Remote access: the paired-host state and this app's own preferences
// ---------------------------------------------------------------------------

/// How the app reaches the host: this computer's socket, or a paired remote
/// host through the relay.
enum Mode {
    Local,
    Remote(PathBuf),
}

/// The paired remote host's keys: `$AGENTHOST_REMOTE`, or `remote.json` in the
/// app's config folder ([`crate::prefs::config_dir`]). The same file
/// `agenthost remote pair --state` writes, so the CLI and this app can share
/// one paired host.
pub fn remote_state_path() -> PathBuf {
    if let Some(p) = std::env::var_os("AGENTHOST_REMOTE") {
        return PathBuf::from(p);
    }
    crate::prefs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("remote.json")
}

/// The tunnel task reports why it closed on a watch channel; a local
/// connection has none. Waits for the report; `None` when there is no tunnel
/// (local). A tunnel whose sender is gone without a report never answers
/// here: the notifications stream ends too, and that ends the link.
async fn next_closed(closed: Option<&mut tokio::sync::watch::Receiver<Option<Closed>>>) -> Option<Closed> {
    match closed {
        Some(c) => match c.changed().await {
            Ok(()) => c.borrow().clone(),
            Err(_) => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

/// Whether a close is one no retry fixes: the device was removed (4401) or
/// is unknown to the relay (4403).
fn is_terminal(c: &Closed) -> bool {
    c.code == 4401 || c.code == 4403
}

/// Sends one link's replies to the UI. After a switch to another host,
/// replies still in flight from the old one are dropped rather than mistaken
/// for the new host's.
#[derive(Clone)]
struct ReplyTo {
    out: std_mpsc::Sender<FromHost>,
    waker: rune::Waker,
    epoch: Arc<Mutex<u64>>,
    mine: u64,
}

impl ReplyTo {
    fn send(&self, m: FromHost) {
        let now = self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        if *now != self.mine {
            return;
        }
        let _ = self.out.send(m);
        drop(now);
        (self.waker)();
    }
}

/// What a command turned out to be.
enum Sorted {
    /// Connect somewhere else.
    Switch(Mode),
    /// Dealt with here: it needs no host connection.
    Handled,
    /// For the connected host.
    ForHost(ToHost),
}

/// How a wait that kept listening for commands ended.
enum Idle<T> {
    Done(T),
    /// Connect somewhere else instead.
    Switch(Mode),
    /// The app is gone.
    Quit,
}

/// The command queue, read whether or not a host is connected: pairing and
/// switching hosts are what a disconnected app needs most.
struct Cmds {
    rx: mpsc::UnboundedReceiver<ToHost>,
    /// Commands for the host that arrived while none was connected; they run
    /// once one answers.
    backlog: VecDeque<ToHost>,
    /// The pairing under way, so a new attempt or Cancel ends it.
    pairing: Option<tokio::task::AbortHandle>,
    out: std_mpsc::Sender<FromHost>,
    waker: rune::Waker,
    /// Counts host switches; see [`ReplyTo`].
    epoch: Arc<Mutex<u64>>,
}

impl Cmds {
    fn sort(&mut self, cmd: ToHost) -> Sorted {
        match cmd {
            ToHost::UseRemote(path) => Sorted::Switch(Mode::Remote(path)),
            ToHost::UseLocal => Sorted::Switch(Mode::Local),
            ToHost::PairRemote { attempt, payload, name } => {
                self.pair(attempt, payload, name);
                Sorted::Handled
            }
            ToHost::CancelPair => {
                if let Some(p) = self.pairing.take() {
                    p.abort();
                }
                Sorted::Handled
            }
            ToHost::CheckDesktopUpdate => {
                let out = self.out.clone();
                let waker = self.waker.clone();
                tokio::spawn(async move {
                    let st = crate::updater::check_now().await;
                    let _ = out.send(FromHost::DesktopUpdate(st));
                    waker();
                });
                Sorted::Handled
            }
            ToHost::ApplyDesktopUpdate => {
                let out = self.out.clone();
                let waker = self.waker.clone();
                tokio::spawn(async move {
                    let out_emit = out.clone();
                    let waker_emit = waker.clone();
                    let res = crate::updater::apply_now(move |st| {
                        let _ = out_emit.send(FromHost::DesktopUpdate(st));
                        waker_emit();
                    })
                    .await;
                    match res {
                        Ok(true) => {
                            let _ = out.send(FromHost::DesktopRelaunchReady);
                            waker();
                        }
                        Ok(false) => {}
                        Err(e) => {
                            let mut st = crate::updater::DesktopUpdateStatus::default();
                            st.phase = agenthost_proto::UpdatePhase::Failed;
                            st.error = Some(e);
                            let _ = out.send(FromHost::DesktopUpdate(st));
                            waker();
                        }
                    }
                });
                Sorted::Handled
            }
            cmd => Sorted::ForHost(cmd),
        }
    }

    /// Pairing runs beside any connection: the host being paired is another
    /// machine, reached through its relay.
    fn pair(&mut self, attempt: u64, payload: String, name: String) {
        if let Some(p) = self.pairing.take() {
            p.abort();
        }
        let (s2, w2) = (self.out.clone(), self.waker.clone());
        let (s3, w3) = (self.out.clone(), self.waker.clone());
        let task = tokio::spawn(async move {
            let r = remote::pair(&payload, &name, move |code| {
                let _ = s2.send(FromHost::PairCode { attempt, code: code.to_string() });
                w2();
            })
            .await;
            let _ = s3.send(FromHost::PairResult { attempt, result: r.map_err(|e| format!("{e:#}")) });
            w3();
        });
        self.pairing = Some(task.abort_handle());
    }

    /// Wait for `fut` (a connect, or the pause before the next try) while
    /// still pairing and switching hosts when asked.
    async fn during<T>(&mut self, fut: impl std::future::Future<Output = T>) -> Idle<T> {
        tokio::pin!(fut);
        loop {
            tokio::select! {
                r = &mut fut => return Idle::Done(r),
                cmd = self.rx.recv() => {
                    let Some(cmd) = cmd else { return Idle::Quit };
                    match self.sort(cmd) {
                        Sorted::Switch(m) => return Idle::Switch(m),
                        Sorted::Handled => {}
                        Sorted::ForHost(cmd) => self.backlog.push_back(cmd),
                    }
                }
            }
        }
    }

    /// From here on the app talks to another host: what was queued or is
    /// still in flight for the old one is dropped, and the UI is told.
    fn switch(&mut self, to: &Mode) {
        self.backlog.clear();
        let mut epoch = self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        *epoch += 1;
        let _ = self.out.send(FromHost::Link { remote: matches!(to, Mode::Remote(_)), switched: true });
        drop(epoch);
        (self.waker)();
    }

    fn reply_to(&self) -> ReplyTo {
        let mine = *self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        ReplyTo { out: self.out.clone(), waker: self.waker.clone(), epoch: self.epoch.clone(), mine }
    }
}

/// `agenthostd` next to this executable, else on PATH.
fn daemon_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            let p = d.join("agenthostd");
            if p.is_file() {
                return p;
            }
        }
    }
    PathBuf::from("agenthostd")
}

/// The host runs as a service (scripts/install.sh): the service manager
/// starts and restarts it. The app starting one too races it at login, and
/// the app's copy runs without the service's settings (its relay).
fn host_service_installed() -> bool {
    let Ok(home) = std::env::var("HOME") else { return false };
    let unit = if cfg!(target_os = "macos") {
        PathBuf::from(&home).join("Library/LaunchAgents/dev.agenthost.host.plist")
    } else {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(&home).join(".config"))
            .join("systemd/user/agenthost.service")
    };
    unit.is_file()
}

fn start_daemon() -> bool {
    if host_service_installed() {
        return false;
    }
    std::process::Command::new(daemon_path())
        .arg("run")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Most audio merged into one `voice.stream_append` when pieces pile up.
const LIVE_MERGE_BYTES: usize = 2 * 1024 * 1024;

/// Live dictation for one connection: requests go one at a time, in order, so audio
/// can't overtake itself. Pieces that queue up while the host decodes are merged,
/// so a busy host gets fewer, larger pieces instead of falling behind.
fn live_dictation(client: Arc<Client>, out: std_mpsc::Sender<FromHost>, waker: rune::Waker) -> mpsc::UnboundedSender<Live> {
    use base64::Engine as _;
    let b64 = |pcm: &[u8]| base64::engine::general_purpose::STANDARD.encode(pcm);
    let (tx, mut rx) = mpsc::unbounded_channel::<Live>();
    tokio::spawn(async move {
        let send = |gen: u64, done: bool, result: Result<Value, RpcError>| {
            let result = result.map(|v| v["text"].as_str().unwrap_or_default().to_string()).map_err(|e| e.message);
            let _ = out.send(FromHost::LiveText { gen, done, result });
            waker();
        };
        // The open stream: (dictation, stream id). None after a failure, so the rest of
        // that dictation is dropped.
        let mut open: Option<(u64, String)> = None;
        let mut next: Option<Live> = None;
        loop {
            let cmd = match next.take() {
                Some(c) => c,
                None => match rx.recv().await {
                    Some(c) => c,
                    None => return,
                },
            };
            let gen = cmd.gen();
            let id = open.as_ref().filter(|(g, _)| *g == gen).map(|(_, id)| id.clone());
            match cmd {
                Live::Begin { gen, sample_rate } => match client.request(m::VOICE_STREAM_BEGIN, json!({"sample_rate": sample_rate})).await {
                    Ok(v) => open = v["stream_id"].as_str().map(|id| (gen, id.to_string())),
                    Err(e) => {
                        open = None;
                        send(gen, true, Err(e));
                    }
                },
                Live::Audio { mut pcm, .. } => {
                    while pcm.len() < LIVE_MERGE_BYTES {
                        match rx.try_recv() {
                            Ok(Live::Audio { gen: g, pcm: more }) if g == gen => pcm.extend_from_slice(&more),
                            Ok(other) => {
                                next = Some(other);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    let Some(id) = id else { continue };
                    let r = client.request(m::VOICE_STREAM_APPEND, json!({"stream_id": id, "data": b64(&pcm)})).await;
                    if r.is_err() {
                        open = None;
                        send(gen, true, r);
                    } else {
                        send(gen, false, r);
                    }
                }
                Live::Finish { pcm, cancel, .. } => {
                    let Some(id) = id else { continue };
                    open = None;
                    let mut p = json!({"stream_id": id, "cancel": cancel});
                    if !pcm.is_empty() && !cancel {
                        p["data"] = json!(b64(&pcm));
                    }
                    let r = client.request(m::VOICE_STREAM_FINISH, p).await;
                    if !cancel {
                        send(gen, true, r);
                    }
                }
            }
        }
    });
    tx
}

/// Terminal traffic in order: each request waits for the one before. Keys typed while
/// one is on its way go together in the next, and only the newest size is sent.
fn terminal_io(client: Arc<Client>) -> mpsc::UnboundedSender<TermCmd> {
    use agenthost_proto::TERMINAL_INPUT_BYTES;
    use base64::Engine as _;
    let (tx, mut rx) = mpsc::unbounded_channel::<TermCmd>();
    tokio::spawn(async move {
        let mut next: Option<TermCmd> = None;
        loop {
            let cmd = match next.take() {
                Some(c) => c,
                None => match rx.recv().await {
                    Some(c) => c,
                    None => return,
                },
            };
            // Failures are the terminal having gone; its `terminal.changed` says so.
            match cmd {
                TermCmd::Input { id, mut data } => {
                    while data.len() < TERMINAL_INPUT_BYTES {
                        match rx.try_recv() {
                            Ok(TermCmd::Input { id: i, data: more }) if i == id => data.extend_from_slice(&more),
                            Ok(other) => {
                                next = Some(other);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    for piece in data.chunks(TERMINAL_INPUT_BYTES) {
                        let data = base64::engine::general_purpose::STANDARD.encode(piece);
                        let _ = client.request(m::TERMINAL_INPUT, json!({"terminal_id": id, "data": data})).await;
                    }
                }
                TermCmd::Resize { id, mut cols, mut rows } => {
                    loop {
                        match rx.try_recv() {
                            Ok(TermCmd::Resize { id: i, cols: c, rows: r }) if i == id => (cols, rows) = (c, r),
                            Ok(other) => {
                                next = Some(other);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    let _ = client.request(m::TERMINAL_RESIZE, json!({"terminal_id": id, "cols": cols, "rows": rows})).await;
                }
                TermCmd::Ack { id, offset } => {
                    let _ = client.request(m::TERMINAL_ACK, json!({"terminal_id": id, "offset": offset})).await;
                }
            }
        }
    });
    tx
}

/// Browser traffic in order (see [`BrowserCmd`]).
fn browser_io(client: Arc<Client>) -> mpsc::UnboundedSender<BrowserCmd> {
    let (tx, mut rx) = mpsc::unbounded_channel::<BrowserCmd>();
    tokio::spawn(async move {
        let mut next: Option<BrowserCmd> = None;
        loop {
            let mut cmd = match next.take() {
                Some(c) => c,
                None => match rx.recv().await {
                    Some(c) => c,
                    None => return,
                },
            };
            loop {
                match rx.try_recv() {
                    Ok(newer) if cmd.superseded_by(&newer) => cmd = newer,
                    Ok(other) => {
                        next = Some(other);
                        break;
                    }
                    Err(_) => break,
                }
            }
            // Failures are the tab having gone; its `browser.changed` says so.
            let _ = match cmd {
                BrowserCmd::Input { tab, input } => client.request(m::BROWSER_INPUT, json!({"tab_id": tab, "input": input})).await,
                BrowserCmd::Resize { tab, width, height, scale } => client.request(m::BROWSER_RESIZE, json!({"tab_id": tab, "width": width, "height": height, "scale": scale})).await,
                BrowserCmd::Ack { tab, frame } => client.request(m::BROWSER_ACK, json!({"tab_id": tab, "frame_id": frame})).await,
            };
        }
    });
    tx
}

/// The newest `browser.frame` waiting for the decoder; a newer one replaces it unseen.
#[derive(Default)]
struct FrameSlot {
    state: Mutex<(Option<Value>, bool)>,
    ready: std::sync::Condvar,
}

impl FrameSlot {
    fn offer(&self, v: Value) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = Some(v);
        self.ready.notify_one();
    }

    fn close(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.1 = true;
        self.ready.notify_one();
    }
}

/// Spawns the `browser-frames` decoder thread lazily on the first incoming frame so remote
/// clients (where the browser panel is disabled) and sessions that never open the browser
/// pay zero extra OS threads.
struct LazyFrameDecoder {
    shown: crate::browser::Shown,
    acks: mpsc::UnboundedSender<ToHost>,
    slot: Option<Arc<FrameSlot>>,
}

impl LazyFrameDecoder {
    fn new(shown: crate::browser::Shown, acks: mpsc::UnboundedSender<ToHost>) -> Self {
        Self { shown, acks, slot: None }
    }

    fn offer(&mut self, v: Value) {
        let slot = self.slot.get_or_insert_with(|| frame_decoder(self.shown.clone(), self.acks.clone()));
        slot.offer(v);
    }
}

impl Drop for LazyFrameDecoder {
    fn drop(&mut self) {
        if let Some(slot) = &self.slot {
            slot.close();
        }
    }
}

/// Decode the browser's frames off the UI thread, straight into the panel's surface, and
/// acknowledge each so the host sends the next. Frames of a tab not on screen are dropped.
fn frame_decoder(shown: crate::browser::Shown, acks: mpsc::UnboundedSender<ToHost>) -> Arc<FrameSlot> {
    use base64::Engine as _;
    let slot = Arc::new(FrameSlot::default());
    let s = slot.clone();
    std::thread::Builder::new()
        .name("browser-frames".into())
        .spawn(move || loop {
            let v = {
                let mut g = s.state.lock().unwrap_or_else(|e| e.into_inner());
                while g.0.is_none() && !g.1 {
                    g = s.ready.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                match g.0.take() {
                    Some(v) => v,
                    None => return,
                }
            };
            let Ok(f) = serde_json::from_value::<agenthost_proto::BrowserFrame>(v) else { continue };
            if shown.tab().as_deref() == Some(f.tab_id.as_str()) {
                if let Some((w, h, px)) = base64::engine::general_purpose::STANDARD.decode(f.data.as_bytes()).ok().and_then(|j| crate::browser::decode_picture(&j)) {
                    shown.show(&f.tab_id, f.frame_id, w, h, px, (f.page_width, f.page_height));
                }
            }
            if acks.send(ToHost::Browser(BrowserCmd::Ack { tab: f.tab_id, frame: f.frame_id })).is_err() {
                return;
            }
        })
        .expect("browser frame thread");
    slot
}

pub fn start(waker: rune::Waker, shown: crate::browser::Shown) -> Bridge {
    start_inner(socket_path(), true, waker, shown)
}

/// Start a bridge pinned to an explicit local host socket without consulting
/// process environment variables or user prefs (used by tests to run in parallel).
#[cfg(test)]
pub fn start_at(socket: PathBuf, waker: rune::Waker, shown: crate::browser::Shown) -> Bridge {
    start_inner(socket, false, waker, shown)
}

/// Like [`start`], but with an explicit local socket path (for tests that still
/// exercise remote-pairing state discovery without mutating `AGENTHOST_SOCKET`).
#[cfg(test)]
pub fn start_with_socket(socket: PathBuf, waker: rune::Waker, shown: crate::browser::Shown) -> Bridge {
    start_inner(socket, true, waker, shown)
}

fn start_inner(socket: PathBuf, check_remote: bool, waker: rune::Waker, shown: crate::browser::Shown) -> Bridge {
    let (tx, cmd_rx) = mpsc::unbounded_channel::<ToHost>();
    let (out_tx, rx) = std_mpsc::channel::<FromHost>();
    let mut frames = LazyFrameDecoder::new(shown, tx.clone());
    std::thread::Builder::new()
        .name("agenthost-bridge".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
            rt.block_on(async move {
                let send = |m: FromHost| {
                    let _ = out_tx.send(m);
                    waker();
                };
                // Where to connect: the state file $AGENTHOST_REMOTE names, the
                // host paired earlier and made the default, or this computer's
                // own host.
                let mut mode = if !check_remote {
                    Mode::Local
                } else if let Some(p) = std::env::var_os("AGENTHOST_REMOTE") {
                    Mode::Remote(PathBuf::from(p))
                } else if crate::prefs::load().prefer_remote && remote_state_path().is_file() {
                    Mode::Remote(remote_state_path())
                } else {
                    Mode::Local
                };
                send(FromHost::Link { remote: matches!(mode, Mode::Remote(_)), switched: false });
                // Whether a paired host exists at all, whatever we connect to first.
                send(FromHost::RemotePaired(
                    if check_remote {
                        DeviceState::load(&remote_state_path()).ok().map(|s| s.host_name)
                    } else {
                        None
                    },
                ));
                if check_remote && crate::updater::passive_checks_enabled() {
                    let out_u = out_tx.clone();
                    let waker_u = waker.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(crate::updater::INITIAL_CHECK_DELAY).await;
                        loop {
                            let st = crate::updater::check_now().await;
                            let _ = out_u.send(FromHost::DesktopUpdate(st));
                            waker_u();
                            tokio::time::sleep(crate::updater::CHECK_EVERY).await;
                        }
                    });
                }
                let mut cmds = Cmds {
                    rx: cmd_rx,
                    backlog: VecDeque::new(),
                    pairing: None,
                    out: out_tx.clone(),
                    waker: waker.clone(),
                    epoch: Arc::new(Mutex::new(0)),
                };
                let mut started = !check_remote; // started a host, or saw one running
                let mut starting = 0u32; // quick tries left for a host we just started
                loop {
                    // One link, local or through the relay, until it ends or a
                    // mode switch arrives. A try that fails says how long to
                    // wait before the next, or where to connect instead.
                    let tried = match &mode {
                        Mode::Local => match cmds.during(Client::connect(&socket)).await {
                            Idle::Done(Ok((c, n))) => {
                                // A host is running (the service, or one we started): after a
                                // disconnect only reconnect, so a restart doesn't race a second host.
                                started = true;
                                starting = 0;
                                Ok((c, n, None, None))
                            }
                            Idle::Done(Err(e)) => {
                                // First launch with no host running: start it.
                                if !started && !socket.exists() && start_daemon() {
                                    started = true;
                                    starting = STARTING_TRIES;
                                    send(FromHost::StartedHost);
                                } else if starting > 0 {
                                    // The host we just started isn't listening yet: look again
                                    // soon, and don't call it disconnected before it had its time.
                                    starting -= 1;
                                } else {
                                    send(FromHost::Disconnected(format!("{e:#}")));
                                }
                                Err(Idle::Done(if starting > 0 { STARTING_RETRY } else { Duration::from_millis(700) }))
                            }
                            Idle::Switch(m) => Err(Idle::Switch(m)),
                            Idle::Quit => return,
                        },
                        Mode::Remote(path) => match DeviceState::load(path) {
                            Err(e) => {
                                send(FromHost::Disconnected(format!("no paired host in {}: {e}", path.display())));
                                Err(Idle::Done(Duration::from_millis(700)))
                            }
                            Ok(st) => match cmds.during(remote::connect(&st)).await {
                                Idle::Done(Ok((c, n, closed))) => Ok((c, n, Some(closed), Some(st.host_name.clone()))),
                                Idle::Done(Err(e)) => {
                                    // A removed or unknown device stays that way; anything
                                    // else (the relay unreachable, the host asleep) may come
                                    // back, so keep trying — slowly for those two.
                                    let terminal = e.downcast_ref::<Closed>().is_some_and(is_terminal);
                                    send(FromHost::Disconnected(format!("{e:#}")));
                                    Err(Idle::Done(Duration::from_secs(if terminal { 30 } else { 2 })))
                                }
                                Idle::Switch(m) => Err(Idle::Switch(m)),
                                Idle::Quit => return,
                            },
                        },
                    };
                    let (client, mut notes, mut closed, remote_name) = match tried {
                        Ok(link) => link,
                        Err(next) => {
                            // Pairing and switching hosts still work through the wait:
                            // a laptop with no host, or a paired host that is asleep
                            // or has removed this device, needs exactly those.
                            let next = match next {
                                Idle::Done(pause) => cmds.during(tokio::time::sleep(pause)).await,
                                Idle::Switch(m) => Idle::Switch(m),
                                Idle::Quit => return,
                            };
                            match next {
                                Idle::Done(()) => {}
                                Idle::Switch(m) => {
                                    cmds.switch(&m);
                                    if matches!(m, Mode::Local) {
                                        started = false; // switching back may start one
                                    }
                                    mode = m;
                                }
                                Idle::Quit => return,
                            }
                            continue;
                        }
                    };
                    let client = Arc::new(client);
                    let admin = client.hello.capabilities.contains(&Capability::Admin);
                    send(FromHost::Connected { admin, remote: remote_name.clone() });
                    let reply = cmds.reply_to();
                    // Watch the session list for changes.
                    let c2 = client.clone();
                    let r2 = reply.clone();
                    tokio::spawn(async move {
                        let r = c2.request(m::SESSION_LIST, json!({"watch": true})).await;
                        r2.send(FromHost::Reply { tag: Tag::Sessions, result: r });
                    });
                    let live_tx = live_dictation(client.clone(), out_tx.clone(), waker.clone());
                    let term_tx = terminal_io(client.clone());
                    let browser_tx = browser_io(client.clone());
                    // A command for this host: live dictation and terminal traffic
                    // go in order, the rest each run on their own.
                    let run = |cmd: ToHost| {
                        let cmd = match cmd {
                            ToHost::Live(l) => {
                                let _ = live_tx.send(l);
                                return;
                            }
                            ToHost::Term(t) => {
                                let _ = term_tx.send(t);
                                return;
                            }
                            ToHost::Browser(b) => {
                                let _ = browser_tx.send(b);
                                return;
                            }
                            cmd => cmd,
                        };
                        let c = client.clone();
                        let reply = reply.clone();
                        tokio::spawn(async move {
                            let msg = match cmd {
                                ToHost::Call { tag, method, params } => FromHost::Reply { tag, result: c.request(method, params).await },
                                ToHost::Upload { local_id, path } => FromHost::Uploaded { local_id, result: c.upload_file(&path).await.map_err(|e| format!("{e:#}")) },
                                ToHost::UploadBytes { local_id, name, mime, data } => FromHost::Uploaded { local_id, result: c.upload(&name, Some(&mime), &data, |_, _| {}).await.map_err(|e| format!("{e:#}")) },
                                ToHost::ReadAttachment { session_id, attachment_id } => {
                                    let result = c.read_attachment(&session_id, &attachment_id).await.map(|(_, data)| data).map_err(|e| format!("{e:#}"));
                                    FromHost::AttachmentRead { attachment_id, result }
                                }
                                ToHost::ReadSessionFileBytes { session_id, path, max_bytes, save_to } => {
                                    let res = read_session_file_bytes(&c, &session_id, &path, max_bytes).await;
                                    match save_to {
                                        Some(dir) => {
                                            let fname = path.rsplit('/').next().unwrap_or(&path).to_string();
                                            let result = match res {
                                                Ok((_, _, data)) => tokio::task::spawn_blocking(move || crate::agentfile::save_unique(&dir, &fname, &data).map_err(|e| format!("it could not be saved: {e}")))
                                                    .await
                                                    .unwrap_or_else(|e| Err(e.to_string())),
                                                Err(e) => Err(e),
                                            };
                                            FromHost::SessionFileDownloaded { session_id, path, result }
                                        }
                                        None => FromHost::SessionFileBytes { session_id, path, result: res },
                                    }
                                }
                                ToHost::Download { session_id, attachment, dir } => {
                                    let id = attachment.attachment_id.clone();
                                    let read = |offset| {
                                        let (c, params) = (c.clone(), crate::agentfile::read_params(&session_id, &id, offset));
                                        async move {
                                            let v = c.request(m::ATTACHMENT_READ, params).await.map_err(|e| e.message)?;
                                            serde_json::from_value(v).map_err(|e| format!("the host's answer was not understood: {e}"))
                                        }
                                    };
                                    let progress = |done, size| reply.send(FromHost::DownloadProgress { attachment_id: id.clone(), done, size });
                                    let result = match crate::agentfile::read_all(read, progress).await {
                                        Ok(data) => tokio::task::spawn_blocking(move || crate::agentfile::save_unique(&dir, &attachment.name, &data).map_err(|e| format!("it could not be saved: {e}")))
                                            .await
                                            .unwrap_or_else(|e| Err(e.to_string())),
                                        Err(e) => Err(e),
                                    };
                                    FromHost::Downloaded { attachment_id: id, result }
                                }
                                ToHost::Transcribe { wav } => FromHost::Transcribed(c.transcribe_wav(&wav, None).await.map_err(|e| format!("{e:#}"))),
                                ToHost::Live(_) | ToHost::Term(_) | ToHost::Browser(_) | ToHost::UseRemote(_) | ToHost::UseLocal | ToHost::PairRemote { .. } | ToHost::CancelPair | ToHost::CheckDesktopUpdate | ToHost::ApplyDesktopUpdate => unreachable!(),
                            };
                            reply.send(msg);
                        });
                    };
                    // What was asked while no host answered runs first.
                    while let Some(cmd) = cmds.backlog.pop_front() {
                        run(cmd);
                    }
                    let mut next_mode: Option<Mode> = None;
                    let mut why: Option<Closed> = None;
                    loop {
                        tokio::select! {
                            cmd = cmds.rx.recv() => {
                                let Some(cmd) = cmd else { return };
                                match cmds.sort(cmd) {
                                    Sorted::Switch(m) => {
                                        next_mode = Some(m);
                                        break;
                                    }
                                    Sorted::Handled => {}
                                    Sorted::ForHost(cmd) => run(cmd),
                                }
                            }
                            n = notes.recv() => {
                                match n {
                                    // Frames go to the decoder, not the UI thread.
                                    Some(n) if n.method == m::N_BROWSER_FRAME => frames.offer(n.params),
                                    Some(n) => send(FromHost::Note(n)),
                                    // The tunnel records why just before the stream
                                    // ends; the watch arm or the code below has it.
                                    None => break,
                                }
                            }
                            c = next_closed(closed.as_mut()) => {
                                if c.is_some() {
                                    why = c;
                                    break;
                                }
                            }
                        }
                    }
                    let next_mode = match next_mode {
                        // A deliberate switch: reconnect at once, no "disconnected".
                        Some(m) => Some(m),
                        None => {
                            // If the notifications ended first, the tunnel may have
                            // recorded its reason after all.
                            let why = why.or_else(|| closed.as_ref().and_then(|c| c.borrow().clone()));
                            let terminal = why.as_ref().is_some_and(is_terminal);
                            send(FromHost::Disconnected(why.map(|c| c.to_string()).unwrap_or_else(|| "the host closed the connection".into())));
                            let pause = if terminal {
                                Duration::from_secs(30)
                            } else if remote_name.is_some() {
                                Duration::from_secs(1)
                            } else {
                                Duration::from_millis(500)
                            };
                            match cmds.during(tokio::time::sleep(pause)).await {
                                Idle::Done(()) => None,
                                Idle::Switch(m) => Some(m),
                                Idle::Quit => return,
                            }
                        }
                    };
                    if let Some(m) = next_mode {
                        cmds.switch(&m);
                        if matches!(m, Mode::Local) {
                            started = false; // switching back may start one
                        }
                        mode = m;
                    }
                }
            });
        })
        .expect("bridge thread");
    Bridge { tx, rx }
}

/// Read raw bytes of a session file via chunked `session.file_read_bytes` (protocol 40).
async fn read_session_file_bytes(
    client: &Client,
    session_id: &str,
    path: &str,
    max_bytes: Option<usize>,
) -> Result<(String, u64, Vec<u8>), String> {
    use agenthost_proto::{SessionFileBytes, FILE_READ_BINARY_MAX_BYTES, FILE_READ_BYTES_CHUNK};
    use base64::Engine as _;

    let mut data: Vec<u8> = Vec::new();
    let mut mime = String::new();
    let mut total_size = 0u64;
    let target_limit = max_bytes.map(|m| m as u64).unwrap_or(FILE_READ_BINARY_MAX_BYTES).min(FILE_READ_BINARY_MAX_BYTES);

    loop {
        let remaining = target_limit.saturating_sub(data.len() as u64);
        if remaining == 0 && !data.is_empty() {
            return Ok((mime, total_size, data));
        }
        let want = (remaining as usize).clamp(1, FILE_READ_BYTES_CHUNK);
        let v = client
            .request(
                m::SESSION_FILE_READ_BYTES,
                json!({
                    "session_id": session_id,
                    "path": path,
                    "offset": data.len() as u64,
                    "max_bytes": want,
                }),
            )
            .await
            .map_err(|e| e.message)?;
        let r: SessionFileBytes = serde_json::from_value(v).map_err(|e| format!("the host's answer was not understood: {e}"))?;
        if mime.is_empty() {
            mime = r.mime;
            total_size = r.size;
        }
        if r.size > FILE_READ_BINARY_MAX_BYTES && max_bytes.is_none() {
            return Err(format!("file is larger than {} MB", FILE_READ_BINARY_MAX_BYTES / (1024 * 1024)));
        }
        let piece = base64::engine::general_purpose::STANDARD
            .decode(r.data.as_bytes())
            .map_err(|_| "the host sent invalid binary data".to_string())?;
        if piece.is_empty() {
            return Ok((mime, total_size, data));
        }
        data.extend_from_slice(&piece);
        let goal = total_size.min(target_limit);
        if data.len() as u64 >= goal {
            data.truncate(goal as usize);
            return Ok((mime, total_size, data));
        }
    }
}
