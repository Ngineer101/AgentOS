//! Method names, notification names and the capability gate.
//!
//! The gate lives here, in the shared crate, so the host and every client
//! agree on which methods a device may call.

use serde::{Deserialize, Serialize};

// ---- Methods (client -> host) ----
pub const HELLO: &str = "hello";
pub const HOST_INFO: &str = "host.info";
pub const HOST_CHECK: &str = "host.check";
/// Signed host release update state and component versions (protocol 38).
pub const HOST_UPDATE_STATUS: &str = "host.update_status";
/// Check GitHub Releases for a newer signed host release (protocol 38).
pub const HOST_UPDATE_CHECK: &str = "host.update_check";
/// Download, verify, install, and restart into the latest signed release (protocol 38).
pub const HOST_UPDATE_APPLY: &str = "host.update_apply";

pub const WORKSPACE_LIST: &str = "workspace.list";
pub const WORKSPACE_ADD: &str = "workspace.add";
pub const WORKSPACE_UPDATE: &str = "workspace.update";
pub const WORKSPACE_REMOVE: &str = "workspace.remove";

pub const SESSION_LIST: &str = "session.list";
pub const SESSION_GET: &str = "session.get";
pub const SESSION_CREATE: &str = "session.create";
pub const SESSION_PROMPT: &str = "session.prompt";
/// Stop the turn. Messages waiting behind it are not sent (`prompt.dropped`).
pub const SESSION_CANCEL: &str = "session.cancel";
/// Take back a message that is still waiting for the agent (protocol 15): a
/// `SessionPromptRemoveParams`. Refused once the agent has it.
pub const SESSION_PROMPT_REMOVE: &str = "session.prompt_remove";
/// Check whether a sent prompt can be edited in-place and whether workspace
/// files changed since its pre-turn checkpoint (protocol 30):
/// `SessionEditPreviewParams`, returns `SessionEditPreview`.
pub const SESSION_EDIT_PREVIEW: &str = "session.edit_preview";
/// Rewind a session to before a sent prompt, optionally restoring pre-turn
/// workspace files, and send the edited prompt in its place (protocol 30):
/// `SessionEditPromptParams`, returns `SessionPromptResult`.
pub const SESSION_EDIT_PROMPT: &str = "session.edit_prompt";
/// Send the waiting messages of a session whose queue is paused
/// (`Session::queue_paused`, protocol 15): a `SessionRef`.
pub const SESSION_QUEUE_RESUME: &str = "session.queue_resume";
pub const SESSION_END: &str = "session.end";
/// End a session if it is live and hide it from the session list.
pub const SESSION_ARCHIVE: &str = "session.archive";
/// Show an archived session in the session list again.
pub const SESSION_UNARCHIVE: &str = "session.unarchive";
/// Start an ended or failed session again with its conversation (protocol
/// 20): a `SessionRef`, returns the session, now `starting`. An archived one
/// is unarchived first. Refused when its agent never started (there is no
/// conversation to pick up) or its workspace is gone; a session that is
/// already live is returned as it is.
pub const SESSION_RESUME: &str = "session.resume";
/// Carry a session on with another agent, or another login of its agent
/// (protocol 35): `SessionHandoffParams`, returns the session, now
/// `starting`. The session keeps its files, branch, waiting messages and
/// approval mode; the new agent starts a conversation of its own, and the
/// host tells it what came before with its first message. Refused while a
/// turn is running (stop it first) and when the new agent is not installed
/// or not signed in. Works for an ended or failed session too, which it
/// starts again.
pub const SESSION_HANDOFF: &str = "session.handoff";
/// Give a session a title of its own (or clear it, back to the host's).
pub const SESSION_RENAME: &str = "session.rename";
/// Pin or unpin a session (protocol 8): `SessionPinParams`, returns the session.
pub const SESSION_PIN: &str = "session.pin";
/// Change one of the agent's session settings (model, effort, …).
pub const SESSION_SET_CONFIG: &str = "session.set_config";
/// Ask a side question (`/btw`) in a fork of the conversation.
pub const SESSION_SIDE_ASK: &str = "session.side_ask";
/// Fork a session into a new standalone session (protocol 28):
/// `SessionForkParams`, returns the new `Session`.
pub const SESSION_FORK: &str = "session.fork";
/// Check worktree state and checkpoint availability before forking
/// (protocol 28): `SessionForkPreviewParams`, returns `SessionForkPreview`.
pub const SESSION_FORK_PREVIEW: &str = "session.fork_preview";
/// The login new sessions in a workspace start with.
/// What a session changed (protocol 11): a `SessionRef`, returns `SessionChanges`.
pub const SESSION_CHANGES: &str = "session.changes";
/// The files in a session's folder: a `SessionRef`, returns `SessionFiles`.
pub const SESSION_FILES: &str = "session.files";
/// One file of a session's folder: `SessionFileReadParams`, returns a `SessionFile`.
pub const SESSION_FILE_READ: &str = "session.file_read";
/// Chunked binary read of a session file (protocol 40):
/// `SessionFileReadBytesParams`, returns `SessionFileBytes`.
pub const SESSION_FILE_READ_BYTES: &str = "session.file_read_bytes";
/// Fast content search across a session's files (protocol 40):
/// `SessionFileSearchParams`, returns `SessionFileSearchResult`.
pub const SESSION_FILE_SEARCH: &str = "session.file_search";
pub const WORKSPACE_SET_DEFAULT_AGENT: &str = "workspace.set_default_agent";

pub const EVENTS_SUBSCRIBE: &str = "events.subscribe";
pub const EVENTS_UNSUBSCRIBE: &str = "events.unsubscribe";

pub const APPROVAL_RESPOND: &str = "approval.respond";
pub const APPROVAL_LIST: &str = "approval.list";
/// Spatial review pins anchored to workspace files/lines (protocol 37).
pub const REVIEW_PIN_LIST: &str = "review_pin.list";
pub const REVIEW_PIN_ADD: &str = "review_pin.add";
pub const REVIEW_PIN_UPDATE: &str = "review_pin.update";
pub const REVIEW_PIN_REMOVE: &str = "review_pin.remove";
pub const REVIEW_PIN_APPLY: &str = "review_pin.apply";
/// Session message and section/block pins (protocol 39).
pub const MESSAGE_PIN_LIST: &str = "message_pin.list";
pub const MESSAGE_PIN_ADD: &str = "message_pin.add";
pub const MESSAGE_PIN_UPDATE: &str = "message_pin.update";
pub const MESSAGE_PIN_REMOVE: &str = "message_pin.remove";
/// Structured choices surfaced by sandboxed agents (`agenthost__ask_decision`,
/// protocol 37). Separate from `approval.*` — never executes host commands.
pub const DECISION_LIST: &str = "decision.list";
pub const DECISION_ANSWER: &str = "decision.answer";
/// How much a session asks first (protocol 22): `SessionApprovalModeParams`,
/// returns the session. Any device that may answer approvals may choose not
/// to be asked; the first `run_everything` on a host needs `confirmed`.
pub const SESSION_SET_APPROVAL_MODE: &str = "session.set_approval_mode";
/// What still asks in Run everything, and whether its warning was confirmed:
/// returns `ApprovalSettings`.
pub const APPROVAL_SETTINGS: &str = "approval.settings";
/// Let one session reach a host it was refused (protocol 24):
/// `SessionAllowHostParams`, returns the session. The same as answering yes
/// when it asked, so any device that answers approvals may; adding the host
/// to the workspace is `workspace.update`, an admin's.
pub const SESSION_ALLOW_HOST: &str = "session.allow_host";
/// Change what still asks in Run everything: a `StillAsk`, returns `ApprovalSettings`.
pub const APPROVAL_SET_STILL_ASK: &str = "approval.set_still_ask";

pub const CONNECTOR_LIST: &str = "connector.list";
pub const CONNECTOR_ADD: &str = "connector.add";
pub const CONNECTOR_UPDATE: &str = "connector.update";
pub const CONNECTOR_REMOVE: &str = "connector.remove";
pub const CONNECTOR_SIGN_IN: &str = "connector.sign_in";
pub const CONNECTOR_REFRESH: &str = "connector.refresh";
/// The host's own tools and whether each asks first.
pub const BUILTIN_LIST: &str = "builtin.list";
/// Let one of the host's own tools run without asking (or ask again).
pub const BUILTIN_SET_POLICY: &str = "builtin.set_policy";
/// Search the integrations.sh catalog for MCP servers.
pub const CONNECTOR_SEARCH: &str = "connector.search";

/// Skills installed on the host's computer and whether each is approved
/// (protocol 16): `SkillListParams`, returns a `SkillList`.
pub const SKILL_LIST: &str = "skill.list";
/// What approving a skill would hand to agents: `SkillReadParams`, returns `SkillContents`.
pub const SKILL_READ: &str = "skill.read";
/// Approve a skill as it is installed now: `SkillApproveParams`, returns the `Skill`.
pub const SKILL_APPROVE: &str = "skill.approve";
/// Turn an approved skill on in every workspace, or off: `SkillUpdateParams`.
pub const SKILL_UPDATE: &str = "skill.update";
/// Take a skill's approval back: `{"skill_id"}`.
pub const SKILL_REVOKE: &str = "skill.revoke";

/// New workspaces from any client (phones too), but only inside the project
/// folders chosen on the desktop (`project.set_roots`, admin only).
pub const PROJECT_BROWSE: &str = "project.browse";
pub const PROJECT_CREATE: &str = "project.create";
pub const PROJECT_SET_ROOTS: &str = "project.set_roots";

/// Agent profiles: extra logins of an agent, each with its own config folder.
/// `host.info` lists them too (one `agents` entry per login).
pub const AGENT_PROFILE_LIST: &str = "agent.profile_list";
pub const AGENT_PROFILE_ADD: &str = "agent.profile_add";
pub const AGENT_PROFILE_REMOVE: &str = "agent.profile_remove";
/// Sign an agent in from this device (protocol 17; see [`crate::login`]):
/// `AgentLoginStartParams`, returns the `AgentLogin` with the page to open.
pub const AGENT_LOGIN_START: &str = "agent.login_start";
/// The code the sign-in page showed: `AgentLoginCodeParams`.
pub const AGENT_LOGIN_CODE: &str = "agent.login_code";
/// Give a sign-in up: an `AgentLoginRef`.
pub const AGENT_LOGIN_CANCEL: &str = "agent.login_cancel";

/// Model gateways (protocol 18; see [`crate::model_gateway`]). The list
/// never carries a key.
pub const MODEL_GATEWAY_LIST: &str = "model_gateway.list";
/// Set a gateway up or replace its key: `ModelGatewaySetParams`, returns the
/// `ModelGateway`.
pub const MODEL_GATEWAY_SET: &str = "model_gateway.set";
/// `ModelGatewayRef`.
pub const MODEL_GATEWAY_REMOVE: &str = "model_gateway.remove";

pub const DEVICE_LIST: &str = "device.list";
pub const DEVICE_PAIR_START: &str = "device.pair_start";
pub const DEVICE_PAIR_CONFIRM: &str = "device.pair_confirm";
pub const DEVICE_RENAME: &str = "device.rename";
pub const DEVICE_REVOKE: &str = "device.revoke";
/// Configure or clear the host's relay URL at runtime (`RelaySetParams`,
/// protocol 36, admin only); returns the new `RelayStatus`.
pub const RELAY_SET: &str = "relay.set";

/// Send a file to the host in pieces: `upload.begin`, then `upload.append`
/// until all bytes are sent, then `upload.finish`, which returns an
/// [`crate::Attachment`] to pass to `session.prompt` or `voice.transcribe`.
pub const UPLOAD_BEGIN: &str = "upload.begin";
pub const UPLOAD_APPEND: &str = "upload.append";
pub const UPLOAD_FINISH: &str = "upload.finish";
/// An image sent with a prompt, in pieces (protocol 7): give `offset` 0,
/// then the end of each piece, until all `size` bytes are in. The host keeps
/// a session's sent images as long as the session, so clients can show them
/// again in the transcript. Files agents send (`agent.file`, protocol 13)
/// are read the same way.
pub const ATTACHMENT_READ: &str = "attachment.read";

/// The local speech-to-text model: whether it is installed, downloading or ready.
pub const VOICE_STATUS: &str = "voice.status";
/// Download and install the speech model (once per host).
pub const VOICE_DOWNLOAD: &str = "voice.download";
/// Turn an uploaded recording (WAV) into text. The recording is deleted after.
pub const VOICE_TRANSCRIBE: &str = "voice.transcribe";
/// Live dictation: `voice.stream_begin` opens a stream, each
/// `voice.stream_append` feeds it audio and answers with the text so far,
/// `voice.stream_finish` ends it with the final text. Only when
/// [`crate::VoiceStatus::streaming`] is true. Streams left alone for a minute
/// are dropped.
pub const VOICE_STREAM_BEGIN: &str = "voice.stream_begin";
pub const VOICE_STREAM_APPEND: &str = "voice.stream_append";
pub const VOICE_STREAM_FINISH: &str = "voice.stream_finish";

/// Screen sharing through screen-relay: what can be shown, and the policy.
pub const SCREEN_STATUS: &str = "screen.status";
/// Start the engine (if needed) and get a one-time ticket for `screen.attach`.
pub const SCREEN_START: &str = "screen.start";
/// Stop the engine and close every viewer.
pub const SCREEN_STOP: &str = "screen.stop";
/// The first message on a new tunnel: turn it into a screen stream. After the
/// response, the tunnel carries screen-relay `nsl1` messages, not JSON-RPC.
pub const SCREEN_ATTACH: &str = "screen.attach";
/// Allow phones to watch (and click and type). Desktop only.
pub const SCREEN_SET_POLICY: &str = "screen.set_policy";

/// Push notifications through APNs. Usually the relay that serves the
/// phone's build of the app sends them to Apple (`push.register` with
/// `gateway`, protocol 6); otherwise the host does, with an APNs key of its
/// own (`push.set_key`, which a phone may call while pairing: it is only the
/// host's credential for Apple). Either way every notification's content is
/// encrypted to the receiving phone.
pub const PUSH_STATUS: &str = "push.status";
pub const PUSH_SET_KEY: &str = "push.set_key";
pub const PUSH_CLEAR_KEY: &str = "push.clear_key";
pub const PUSH_REGISTER: &str = "push.register";
pub const PUSH_UNREGISTER: &str = "push.unregister";
pub const PUSH_SET_PREFS: &str = "push.set_prefs";
pub const PUSH_TEST: &str = "push.test";

/// A desktop app says whether you are at it: its window is focused and has had
/// input in the last few minutes. It says so again every minute while that
/// holds; the host forgets it after 150 seconds of silence or when the
/// connection closes. While any connection is present, phones are not
/// notified. Phones don't call this.
pub const CLIENT_PRESENCE: &str = "client.presence";

/// Automations: saved sessions that run on a schedule, from a webhook or by
/// hand. Phones may manage them, except webhook triggers and pre-approved
/// tools, which the host checks per field (admin only).
pub const AUTOMATION_LIST: &str = "automation.list";
pub const AUTOMATION_GET: &str = "automation.get";
pub const AUTOMATION_CREATE: &str = "automation.create";
pub const AUTOMATION_UPDATE: &str = "automation.update";
pub const AUTOMATION_DELETE: &str = "automation.delete";
pub const AUTOMATION_RUN_NOW: &str = "automation.run_now";
/// Runs of one automation, newest first.
pub const AUTOMATION_RUNS: &str = "automation.runs";
/// Check a cron expression: in words, and its next times.
pub const AUTOMATION_CHECK_SCHEDULE: &str = "automation.check_schedule";

/// Notes (protocol 9): plain-text ideas and todos kept with a workspace for
/// later. Phones may manage them: a note only becomes a prompt when the user
/// starts a session from it.
pub const NOTE_LIST: &str = "note.list";
/// Usage numbers for a Home screen (protocol 23): [`crate::StatsParams`] in,
/// [`crate::Stats`] out. Counts only; nothing a device that reads sessions
/// could not count itself.
pub const STATS_GET: &str = "stats.get";
/// Deep token usage, MCP/skills context overhead, model pricing & session
/// telemetry (protocol 31): [`crate::UsageParams`] in, [`crate::UsageReport`] out.
pub const USAGE_GET: &str = "usage.get";
/// Deep per-session token & technical forensics (protocol 31):
/// [`crate::UsageSessionParams`] in, [`crate::SessionUsageDetail`] out.
pub const USAGE_SESSION: &str = "usage.session";
/// Update host-wide harness-aware MCP deferral policy (protocol 31, admin only):
/// [`crate::McpDeferralPolicy`] in, [`crate::McpDeferralPolicy`] out.
pub const USAGE_SET_DEFERRAL: &str = "usage.set_deferral";
/// Provider quota & rolling usage limits across logged-in agents (protocol 32):
/// [`crate::UsageQuotasParams`] in, [`crate::UsageQuotasReport`] out.
pub const USAGE_QUOTAS: &str = "usage.quotas";
pub const NOTE_CREATE: &str = "note.create";
pub const NOTE_UPDATE: &str = "note.update";
pub const NOTE_DELETE: &str = "note.delete";

/// Workspace memory (protocol 27; see [`crate::memory`]). Phones may manage
/// it, like notes: memory only reaches an agent as text in a session the user
/// could prompt anyway.
pub const MEMORY_PAGES: &str = "memory.pages";
pub const MEMORY_PAGE_SAVE: &str = "memory.page_save";
pub const MEMORY_PAGE_DELETE: &str = "memory.page_delete";
pub const MEMORY_REVISIONS: &str = "memory.revisions";
pub const MEMORY_REVERT: &str = "memory.revert";
pub const MEMORY_CONSOLIDATE: &str = "memory.consolidate";

/// Terminals: shells the host runs as you, outside any sandbox (protocol 10;
/// see [`crate::terminal`]). Admin only: a terminal can do anything you can.
pub const TERMINAL_LIST: &str = "terminal.list";
/// Start your login shell in a new terminal: `TerminalOpenParams`, returns the `Terminal`.
pub const TERMINAL_OPEN: &str = "terminal.open";
/// Get a terminal's output on this connection, as `terminal.output` notifications.
pub const TERMINAL_ATTACH: &str = "terminal.attach";
/// Stop getting a terminal's output. The shell keeps running.
pub const TERMINAL_DETACH: &str = "terminal.detach";
/// Keystrokes (or a paste) for the shell.
pub const TERMINAL_INPUT: &str = "terminal.input";
pub const TERMINAL_RESIZE: &str = "terminal.resize";
/// How much output this connection has processed, so the host sends more.
pub const TERMINAL_ACK: &str = "terminal.ack";
/// End the shell (hang up) and forget the terminal.
pub const TERMINAL_CLOSE: &str = "terminal.close";

/// The browser: a Chromium per workspace, signed in to what you signed in to
/// there (protocol 12; see [`crate::browser`]). Admin only: it can act as you.
/// Whether this host can run one, and each workspace's browser: a `BrowserList`.
pub const BROWSER_LIST: &str = "browser.list";
/// A new tab: `BrowserOpenParams`, returns the `BrowserTab`.
pub const BROWSER_OPEN: &str = "browser.open";
pub const BROWSER_NAVIGATE: &str = "browser.navigate";
pub const BROWSER_RESIZE: &str = "browser.resize";
/// Get a tab's picture on this connection, as `browser.frame` notifications.
pub const BROWSER_ATTACH: &str = "browser.attach";
pub const BROWSER_DETACH: &str = "browser.detach";
/// This connection drew a tab's frames up to one, so the host sends more.
pub const BROWSER_ACK: &str = "browser.ack";
/// A click, key or paste for a tab.
pub const BROWSER_INPUT: &str = "browser.input";
/// The text selected in a tab, to copy: a `BrowserSelection`.
pub const BROWSER_SELECTION: &str = "browser.selection";
pub const BROWSER_CLOSE_TAB: &str = "browser.close_tab";
/// Quit a workspace's browser. Its profile (your sign-ins) stays.
pub const BROWSER_STOP: &str = "browser.stop";
/// Quit a workspace's browser and delete its profile: signed out everywhere.
pub const BROWSER_CLEAR: &str = "browser.clear";
/// Open a workspace's browser as a window on the host's computer, for sign-ins that need
/// the browser's own prompts (passkeys): `BrowserWindowParams`, returns the `BrowserInfo`.
pub const BROWSER_WINDOW: &str = "browser.window";

// ---- Notifications (host -> client) ----
/// A sign-in moved on (its page is known, it finished or failed). Params are
/// an [`crate::AgentLogin`]. Sent to every connection; after `done`, read
/// `host.info` again.
pub const N_AGENT_LOGIN_CHANGED: &str = "agent.login_changed";
/// A persisted event; params are an [`crate::Event`].
pub const N_EVENT: &str = "event";
/// An ephemeral streaming chunk that will be coalesced into a later event.
pub const N_SESSION_DELTA: &str = "session.delta";
/// Client → host notification: one `session.delta` arrived (protocol 33,
/// only from clients that said `delta_ack` in `hello`). Params:
/// `{"session_id": …}`.
pub const N_SESSION_DELTA_ACK: &str = "session.delta_ack";
/// A session was created or changed; params are a [`crate::Session`].
pub const N_SESSION_CHANGED: &str = "session.changed";
/// A pairing handshake finished and waits for confirmation on the desktop.
pub const N_PAIRING_PENDING: &str = "pairing.pending";
/// A pairing finished (confirmed, refused or expired).
pub const N_PAIRING_DONE: &str = "pairing.done";
/// Sent to a device right before the host closes its connection after revoking it.
pub const N_DEVICE_REVOKED: &str = "device.revoked";
/// A connector's status or tools changed on its own (sign-in finished or
/// failed). Params: `{"connector_id"}`. Admin connections only.
pub const N_CONNECTOR_CHANGED: &str = "connector.changed";
/// The speech model's status changed (download progress, installed, failed).
/// Params are a [`crate::VoiceStatus`]. Sent to every connection.
pub const N_VOICE_CHANGED: &str = "voice.changed";
/// Screen sharing started, stopped or its policy changed. Params are a
/// [`crate::ScreenStatus`]. Sent to every connection.
pub const N_SCREEN_CHANGED: &str = "screen.changed";
/// An automation changed or a run of it started or finished. Params are an
/// [`crate::AutomationChanged`]. Sent to every connection.
pub const N_AUTOMATION_CHANGED: &str = "automation.changed";
/// A note was created, changed or deleted. Params are a
/// [`crate::NoteChanged`]. Sent to every connection.
pub const N_NOTE_CHANGED: &str = "note.changed";
/// A memory or a workspace's suggestions changed. Params are a
/// [`crate::MemoryChanged`]. Sent to every connection.
pub const N_MEMORY_CHANGED: &str = "memory.changed";
/// The next bytes of a terminal this connection attached to. Params are a
/// [`crate::TerminalOutput`].
pub const N_TERMINAL_OUTPUT: &str = "terminal.output";
/// A terminal opened, was resized, ended or was closed. Params are a
/// [`crate::TerminalChanged`]. Sent to admin connections.
pub const N_TERMINAL_CHANGED: &str = "terminal.changed";
/// The latest picture of a tab this connection attached to. Params are a
/// [`crate::BrowserFrame`].
pub const N_BROWSER_FRAME: &str = "browser.frame";
/// A workspace's browser or one of its tabs changed. Params are a
/// [`crate::BrowserChanged`]. Sent to admin connections.
pub const N_BROWSER_CHANGED: &str = "browser.changed";

/// One login's limits arrived after a progressive `usage.quotas` call
/// (protocol 34). Params are a [`crate::ProviderQuota`]. Sent to every
/// connection that may read.
pub const N_USAGE_QUOTA_CHANGED: &str = "usage.quota_changed";
/// A spatial review pin was added, updated, applied or removed (protocol 37).
/// Params are a [`crate::ReviewPinChanged`]. Sent to every connection.
pub const N_REVIEW_PIN_CHANGED: &str = "review_pin.changed";
/// An agent decision opened or resolved (protocol 37). Params are a
/// [`crate::DecisionChanged`]. Sent to every connection.
pub const N_DECISION_CHANGED: &str = "decision.changed";
/// The host's update status or download progress changed (protocol 38).
/// Params are a [`crate::HostUpdateStatus`]. Sent to every connection.
pub const N_HOST_UPDATE_CHANGED: &str = "host.update_changed";
/// A session message or section pin was added, renamed, or removed (protocol 39).
/// Params are a [`crate::MessagePinChanged`]. Sent to every connection.
pub const N_MESSAGE_PIN_CHANGED: &str = "message_pin.changed";

/// One permission a device holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Read host status, workspaces, connectors, devices.
    Read,
    /// Create, prompt, cancel and end sessions; subscribe to events.
    Sessions,
    /// Answer MCP approval requests.
    Approvals,
    /// Change workspaces, connectors, policy and devices. Desktop only.
    Admin,
}

impl Capability {
    /// Everything: the local desktop and command-line client.
    pub fn desktop() -> Vec<Capability> {
        vec![
            Capability::Read,
            Capability::Sessions,
            Capability::Approvals,
            Capability::Admin,
        ]
    }
    /// A paired phone: sessions and approvals, never policy.
    pub fn phone() -> Vec<Capability> {
        vec![
            Capability::Read,
            Capability::Sessions,
            Capability::Approvals,
        ]
    }
}

/// The capability a method requires, or `None` for an unknown method.
pub fn required_capability(method: &str) -> Option<Capability> {
    use Capability::*;
    Some(match method {
        HELLO | HOST_INFO | HOST_UPDATE_STATUS | WORKSPACE_LIST | CONNECTOR_LIST | DEVICE_LIST | SESSION_LIST
        | SESSION_GET | APPROVAL_LIST | VOICE_STATUS | AGENT_PROFILE_LIST | BUILTIN_LIST
        | SCREEN_STATUS | PUSH_STATUS | AUTOMATION_LIST | AUTOMATION_GET | AUTOMATION_RUNS
        | AUTOMATION_CHECK_SCHEDULE | NOTE_LIST | SKILL_LIST | MODEL_GATEWAY_LIST | MEMORY_PAGES
        | MEMORY_REVISIONS | APPROVAL_SETTINGS | STATS_GET | USAGE_GET | USAGE_SESSION
        | USAGE_QUOTAS | REVIEW_PIN_LIST | MESSAGE_PIN_LIST | DECISION_LIST => Read,
        SESSION_CREATE | SESSION_PROMPT | SESSION_CANCEL | SESSION_PROMPT_REMOVE | SESSION_EDIT_PREVIEW | SESSION_EDIT_PROMPT | SESSION_QUEUE_RESUME | SESSION_END | SESSION_ARCHIVE
        | SESSION_UNARCHIVE | SESSION_RESUME | SESSION_HANDOFF | SESSION_RENAME | SESSION_PIN | SESSION_SET_CONFIG | SESSION_SIDE_ASK | SESSION_FORK | SESSION_FORK_PREVIEW | WORKSPACE_SET_DEFAULT_AGENT | EVENTS_SUBSCRIBE
        | EVENTS_UNSUBSCRIBE | UPLOAD_BEGIN | UPLOAD_APPEND | UPLOAD_FINISH | ATTACHMENT_READ | VOICE_DOWNLOAD
        // What the session's agent can already read out in the conversation.
        | SESSION_CHANGES | SESSION_FILES | SESSION_FILE_READ | SESSION_FILE_READ_BYTES | SESSION_FILE_SEARCH
        | VOICE_TRANSCRIBE | VOICE_STREAM_BEGIN | VOICE_STREAM_APPEND | VOICE_STREAM_FINISH
        // Bounded by the project folders, which only an admin sets.
        | PROJECT_BROWSE | PROJECT_CREATE
        // Bounded by the screen policy, which only an admin sets.
        | SCREEN_START | SCREEN_STOP | SCREEN_ATTACH
        // A device's own notifications; the key only lets the host talk to Apple.
        | PUSH_SET_KEY | PUSH_REGISTER | PUSH_UNREGISTER | PUSH_SET_PREFS | PUSH_TEST
        // Keeps notifications off phones while it holds, as unregistering them would.
        | CLIENT_PRESENCE
        // A deferred session.create + session.prompt. Webhook triggers and
        // pre-approved tools widen policy: the host requires admin for those.
        | AUTOMATION_CREATE | AUTOMATION_UPDATE | AUTOMATION_DELETE | AUTOMATION_RUN_NOW
        | NOTE_CREATE | NOTE_UPDATE | NOTE_DELETE
        | REVIEW_PIN_ADD | REVIEW_PIN_UPDATE | REVIEW_PIN_REMOVE | REVIEW_PIN_APPLY
        | MESSAGE_PIN_ADD | MESSAGE_PIN_UPDATE | MESSAGE_PIN_REMOVE
        | DECISION_ANSWER
        | MEMORY_PAGE_SAVE | MEMORY_PAGE_DELETE | MEMORY_REVERT | MEMORY_CONSOLIDATE
        // Runs only the agent's own login command; the account is the one
        // you sign in to in your own browser.
        | AGENT_LOGIN_START | AGENT_LOGIN_CODE | AGENT_LOGIN_CANCEL
        // Hardcoded repo + compiled-in Ed25519 release key + strict upgrade-only:
        // clients cannot pick a URL, binary, or downgrade.
        | HOST_UPDATE_CHECK | HOST_UPDATE_APPLY => Sessions,
        // Not being asked is answering every approval yes ahead of time.
        APPROVAL_RESPOND | SESSION_SET_APPROVAL_MODE | SESSION_ALLOW_HOST => Approvals,
        HOST_CHECK | WORKSPACE_ADD | WORKSPACE_UPDATE | WORKSPACE_REMOVE | CONNECTOR_ADD
        | CONNECTOR_UPDATE | CONNECTOR_REMOVE | CONNECTOR_SIGN_IN | CONNECTOR_REFRESH
        | CONNECTOR_SEARCH | BUILTIN_SET_POLICY | APPROVAL_SET_STILL_ASK | USAGE_SET_DEFERRAL
        | DEVICE_PAIR_START | DEVICE_PAIR_CONFIRM | DEVICE_RENAME | DEVICE_REVOKE | RELAY_SET
        // A profile's folder becomes writable inside every session that uses it.
        | AGENT_PROFILE_ADD | AGENT_PROFILE_REMOVE
        // A key that bills you, used by every session of the agents it serves.
        | MODEL_GATEWAY_SET | MODEL_GATEWAY_REMOVE
        | PROJECT_SET_ROOTS
        // What agents are told to do, in every session that gets the skill.
        | SKILL_READ | SKILL_APPROVE | SKILL_UPDATE | SKILL_REVOKE
        // Lets a phone see, and maybe control, everything you are logged in to.
        | SCREEN_SET_POLICY
        // A shell as you, outside the sandbox, with your logins.
        | TERMINAL_LIST | TERMINAL_OPEN | TERMINAL_ATTACH | TERMINAL_DETACH | TERMINAL_INPUT
        | TERMINAL_RESIZE | TERMINAL_ACK | TERMINAL_CLOSE
        // A browser signed in to your accounts, outside the sandbox.
        | BROWSER_LIST | BROWSER_OPEN | BROWSER_NAVIGATE | BROWSER_RESIZE | BROWSER_ATTACH
        | BROWSER_DETACH | BROWSER_ACK | BROWSER_INPUT | BROWSER_SELECTION | BROWSER_CLOSE_TAB
        | BROWSER_STOP | BROWSER_CLEAR | BROWSER_WINDOW
        | PUSH_CLEAR_KEY => Admin,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_cannot_widen_policy() {
        let phone = Capability::phone();
        for m in [
            WORKSPACE_ADD,
            WORKSPACE_UPDATE,
            WORKSPACE_REMOVE,
            CONNECTOR_ADD,
            CONNECTOR_UPDATE,
            CONNECTOR_REMOVE,
            DEVICE_PAIR_START,
            DEVICE_REVOKE,
            RELAY_SET,
            AGENT_PROFILE_ADD,
            AGENT_PROFILE_REMOVE,
            MODEL_GATEWAY_SET,
            MODEL_GATEWAY_REMOVE,
            PROJECT_SET_ROOTS,
            SKILL_APPROVE,
            SKILL_UPDATE,
            SKILL_REVOKE,
            BUILTIN_SET_POLICY,
            SCREEN_SET_POLICY,
            PUSH_CLEAR_KEY,
            TERMINAL_LIST,
            TERMINAL_OPEN,
            TERMINAL_ATTACH,
            TERMINAL_DETACH,
            TERMINAL_INPUT,
            TERMINAL_RESIZE,
            TERMINAL_ACK,
            TERMINAL_CLOSE,
            BROWSER_LIST,
            BROWSER_OPEN,
            BROWSER_NAVIGATE,
            BROWSER_RESIZE,
            BROWSER_ATTACH,
            BROWSER_DETACH,
            BROWSER_ACK,
            BROWSER_INPUT,
            BROWSER_SELECTION,
            BROWSER_CLOSE_TAB,
            BROWSER_STOP,
            BROWSER_CLEAR,
            BROWSER_WINDOW,
            APPROVAL_SET_STILL_ASK,
            USAGE_SET_DEFERRAL,
        ] {
            assert!(!phone.contains(&required_capability(m).unwrap()), "{m}");
        }
        for m in [
            SESSION_CREATE,
            SESSION_PROMPT,
            APPROVAL_RESPOND,
            EVENTS_SUBSCRIBE,
            HOST_INFO,
            UPLOAD_BEGIN,
            UPLOAD_APPEND,
            UPLOAD_FINISH,
            ATTACHMENT_READ,
            VOICE_STATUS,
            VOICE_DOWNLOAD,
            VOICE_TRANSCRIBE,
            VOICE_STREAM_BEGIN,
            VOICE_STREAM_APPEND,
            VOICE_STREAM_FINISH,
            AGENT_PROFILE_LIST,
            MODEL_GATEWAY_LIST,
            PROJECT_BROWSE,
            PROJECT_CREATE,
            SESSION_ARCHIVE,
            SESSION_UNARCHIVE,
            SESSION_RESUME,
            SESSION_HANDOFF,
            WORKSPACE_SET_DEFAULT_AGENT,
            SESSION_SET_CONFIG,
            SESSION_SIDE_ASK,
            SESSION_FORK,
            SESSION_FORK_PREVIEW,
            SESSION_EDIT_PREVIEW,
            SESSION_EDIT_PROMPT,
            SESSION_CHANGES,
            SESSION_FILES,
            SESSION_FILE_READ,
            SESSION_FILE_READ_BYTES,
            SESSION_FILE_SEARCH,
            SESSION_RENAME,
            SESSION_PIN,
            SESSION_SET_APPROVAL_MODE,
            SESSION_ALLOW_HOST,
            APPROVAL_SETTINGS,
            SCREEN_STATUS,
            SCREEN_START,
            SCREEN_STOP,
            PUSH_STATUS,
            PUSH_SET_KEY,
            PUSH_REGISTER,
            PUSH_UNREGISTER,
            PUSH_SET_PREFS,
            PUSH_TEST,
            AUTOMATION_LIST,
            AUTOMATION_GET,
            AUTOMATION_CREATE,
            AUTOMATION_UPDATE,
            AUTOMATION_DELETE,
            AUTOMATION_RUN_NOW,
            AUTOMATION_RUNS,
            AUTOMATION_CHECK_SCHEDULE,
            NOTE_LIST,
            NOTE_CREATE,
            NOTE_UPDATE,
            NOTE_DELETE,
            REVIEW_PIN_LIST,
            REVIEW_PIN_ADD,
            REVIEW_PIN_UPDATE,
            REVIEW_PIN_REMOVE,
            REVIEW_PIN_APPLY,
            MESSAGE_PIN_LIST,
            MESSAGE_PIN_ADD,
            MESSAGE_PIN_UPDATE,
            MESSAGE_PIN_REMOVE,
            DECISION_LIST,
            DECISION_ANSWER,
            MEMORY_PAGES,
            MEMORY_PAGE_SAVE,
            MEMORY_PAGE_DELETE,
            MEMORY_REVISIONS,
            MEMORY_REVERT,
            MEMORY_CONSOLIDATE,
            STATS_GET,
            USAGE_GET,
            USAGE_SESSION,
            USAGE_QUOTAS,
            AGENT_LOGIN_START,
            AGENT_LOGIN_CODE,
            AGENT_LOGIN_CANCEL,
            HOST_UPDATE_STATUS,
            HOST_UPDATE_CHECK,
            HOST_UPDATE_APPLY,
        ] {
            assert!(phone.contains(&required_capability(m).unwrap()), "{m}");
        }
    }
}
