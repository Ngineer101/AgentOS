//! Sessions, approval modes, configuration options, and session RPC parameters.

use super::agent::AgentKind;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Sessions and events
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Created,
    Starting,
    Idle,
    Running,
    /// Sub-state of `running`: an MCP write call waits for a decision.
    WaitingApproval,
    Ended,
    Failed,
}

impl SessionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionState::Created => "created",
            SessionState::Starting => "starting",
            SessionState::Idle => "idle",
            SessionState::Running => "running",
            SessionState::WaitingApproval => "waiting_approval",
            SessionState::Ended => "ended",
            SessionState::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<SessionState> {
        Some(match s {
            "created" => SessionState::Created,
            "starting" => SessionState::Starting,
            "idle" => SessionState::Idle,
            "running" => SessionState::Running,
            "waiting_approval" => SessionState::WaitingApproval,
            "ended" => SessionState::Ended,
            "failed" => SessionState::Failed,
            _ => return None,
        })
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, SessionState::Ended | SessionState::Failed)
    }

    /// Whether the state machine allows `self -> next`.
    ///
    /// `created -> starting -> idle <-> running -> ended`, with
    /// `waiting_approval` inside `running` and `failed` reachable from any
    /// non-terminal state. A resumed session goes back through `starting`,
    /// and so does an ended or failed one that is started again
    /// (`session.resume`): that is the only way out of a terminal state.
    pub fn can_transition_to(&self, next: SessionState) -> bool {
        use SessionState::*;
        if self.is_terminal() {
            return next == Starting;
        }
        if next == Failed {
            return true;
        }
        matches!(
            (self, next),
            (Created, Starting)
                | (Starting, Idle)
                | (Idle, Running)
                | (Running, Idle)
                | (Running, WaitingApproval)
                | (WaitingApproval, Running)
                | (WaitingApproval, Idle)
                | (Idle, Ended)
                | (Running, Ended)
                | (WaitingApproval, Ended)
                | (Created, Ended)
                | (Starting, Ended)
                // Resume after a host restart.
                | (Idle, Starting)
                | (Running, Starting)
                | (WaitingApproval, Starting)
        )
    }
}

impl std::fmt::Display for SessionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub session_id: String,
    pub workspace_id: String,
    pub agent: AgentKind,
    /// The [`AgentProfile`] the session runs as; `None` for the agent's default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub state: SessionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    /// The session's name: the user's own (`session.rename`), else the
    /// host's (the agent's title for it, or its first message until the
    /// agent gives one). `None` only before the first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Sequence number of the newest event (0 when there are none).
    pub last_seq: i64,
    /// When the user archived it: hidden from `session.list` unless asked
    /// for (`archived: true`). Archived sessions have ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    /// The session's own git worktree, for sessions in a git workspace:
    /// each session works on a branch of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<SessionWorktree>,
    /// The agent's settings for this session (model, effort, …) as it last
    /// reported them; empty when it reports none. Change one with
    /// `session.set_config`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_options: Vec<SessionConfigOption>,
    /// The agent can answer side questions (`session.side_ask`, the `/btw`
    /// command) in a fork of the conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub side_questions: bool,
    /// The slash commands the agent takes in this session, as it last
    /// reported them: its own and the session's skills. A client offers them
    /// as you type "/", and sends the one chosen as the start of a message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<SessionCommand>,
    /// The pull request the session opened (its newest, when it opened
    /// more than one). Clients show its number ("#48") in the session list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<SessionPullRequest>,
    /// The automation this session is a run of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    /// When the user pinned it (`session.pin`, protocol 8): clients list
    /// pinned sessions first, in the order they were pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<i64>,
    /// Messages are waiting and will not be sent by themselves: the turn
    /// before them did not finish, or the host restarted. `session.queue_resume`
    /// sends them; a new message is answered first and leaves them waiting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue_paused: bool,
    /// How much the session asks before the host's own tools and connectors'
    /// write tools run (protocol 22, `session.set_approval_mode`). Runs of
    /// automations always ask as their automation says, whatever this is.
    #[serde(default, skip_serializing_if = "ApprovalMode::is_ask")]
    pub approval_mode: ApprovalMode,
    /// Hosts this session may reach besides its agent's and its workspace's
    /// (`name:port`): ones you allowed when it asked, or after it was refused
    /// (protocol 24).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    /// The session this one was forked from (`session.fork`, protocol 28).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<SessionForkOrigin>,
}

/// Where a forked session branched from (protocol 28).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionForkOrigin {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// How much a session asks first (protocol 22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Everything that asks today asks.
    #[default]
    Ask,
    /// Pushes (not force-pushes) and pull requests run without asking, as do
    /// the commands the user allowed; the rest asks.
    AskLess,
    /// Nothing asks but what [`StillAsk`] keeps: commands, installs, pushes,
    /// pull requests, connectors' write tools and the browser run as the user.
    RunEverything,
}

impl ApprovalMode {
    pub fn is_ask(&self) -> bool {
        *self == ApprovalMode::Ask
    }
}

/// What still asks in [`ApprovalMode::RunEverything`]: one set for the host,
/// changed only from the desktop (`approval.set_still_ask`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StillAsk {
    /// A force-push, which can drop commits on the remote.
    pub force_push: bool,
    /// Commands that sign in, change a CLI's login or read secrets
    /// (`gh auth`, `aws configure`, `op`, `gpg`, …).
    pub secrets: bool,
    /// Installing a tool, whose package scripts run as the user.
    pub install: bool,
}

impl Default for StillAsk {
    fn default() -> Self {
        StillAsk { force_push: true, secrets: true, install: false }
    }
}

/// `session.set_approval_mode`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionApprovalModeParams {
    pub session_id: String,
    pub mode: ApprovalMode,
    /// The user has seen the warning: the first `run_everything` on a host is
    /// refused with `codes::CONFIRMATION_REQUIRED` until it comes with this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirmed: bool,
}

/// `approval.settings` and `approval.set_still_ask`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApprovalSettings {
    pub still_ask: StillAsk,
    /// Someone confirmed the warning on this host already, so clients switch
    /// to `run_everything` without showing it.
    pub run_everything_confirmed: bool,
}

/// A pull request a session opened.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionPullRequest {
    pub number: u64,
    pub url: String,
    /// Whether it is still open, as the host last saw it on GitHub (it
    /// checks open ones every few minutes). Unknown until the first check,
    /// and from hosts before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<PullRequestState>,
}

/// Where a pull request stands. A draft is open.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    Merged,
    /// Closed without merging.
    Closed,
}

impl PullRequestState {
    /// gh's `state` ("OPEN", "MERGED", "CLOSED").
    pub fn from_gh(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "OPEN" => Some(Self::Open),
            "MERGED" => Some(Self::Merged),
            "CLOSED" => Some(Self::Closed),
            _ => None,
        }
    }
}

impl SessionPullRequest {
    /// The last pull request link in some text: `gh pr create` prints the
    /// new one's ("https://github.com/o/r/pull/48"), and names the existing
    /// one when the branch already has one.
    pub fn find_in(text: &str) -> Option<Self> {
        text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '(' | ')'))
            .rev()
            .find_map(|w| {
                let w = w.trim_end_matches(['.', ',', ':', ';']);
                let rest = w.strip_prefix("https://")?;
                // host/owner/repo/pull/N, nothing after N.
                let parts: Vec<&str> = rest.split('/').collect();
                let [host, owner, repo, "pull", n] = parts[..] else { return None };
                if [host, owner, repo].iter().any(|p| p.is_empty()) || n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some(Self { number: n.parse().ok()?, url: w.to_string(), state: None })
            })
    }
}

/// Where a session's worktree is and which branch it is on. Named when the
/// session is created; the folder and the branch are there once it has
/// started (a session that is `created` or `starting` may not have them yet).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionWorktree {
    pub path: String,
    pub branch: String,
}

/// One of an agent's session settings (ACP `configOptions`, `select` kind).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// ACP's category: `model`, `thought_level` (effort), `mode`, … Clients
    /// show `model` and `thought_level` in the composer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub current_value: String,
    pub options: Vec<SessionConfigValue>,
}

/// A slash command an agent takes (ACP `available_commands_update`): one of
/// its own, or a skill the session has.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionCommand {
    /// Without the slash: `review`, `project:release`.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What to type after it, when it takes something: `[file]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionConfigValue {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionRenameParams {
    pub session_id: String,
    /// The new title; empty or omitted clears it (the host's title shows again).
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionPinParams {
    pub session_id: String,
    /// Pin it (`true`) or unpin it (`false`).
    pub pinned: bool,
}

/// Longest session title, in characters.
pub const MAX_SESSION_TITLE: usize = 120;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSetConfigParams {
    pub session_id: String,
    pub config_id: String,
    pub value: String,
}

/// A side question (`/btw`): asked in a fork of the conversation, so the
/// session itself is neither interrupted nor changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSideAskParams {
    pub session_id: String,
    /// Continue this side conversation; omitted to start a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_id: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSideAskResult {
    pub side_id: String,
}

/// Which workspace files a forked session starts with (protocol 28).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForkFilesMode {
    /// Branch from the parent's current HEAD and copy uncommitted + untracked changes.
    #[default]
    IncludeUncommitted,
    /// Branch cleanly from the parent's current HEAD (no uncommitted changes).
    LastCommit,
    /// Restore the git tree checkpoint captured at the chosen cursor.
    Checkpoint,
}

/// `session.fork_preview` (protocol 28).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionForkPreviewParams {
    pub session_id: String,
    /// Optional ACP cursor id for an earlier-message fork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_id: Option<String>,
}

/// What a client needs before prompting the user on how to fork files (protocol 28).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionForkPreview {
    pub has_worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub uncommitted_files: usize,
    pub untracked_files: usize,
    /// Whether a file-tree checkpoint is available for the requested `cursor_id`.
    #[serde(default)]
    pub has_checkpoint: bool,
}

/// `session.fork` (protocol 28).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionForkParams {
    pub session_id: String,
    /// Optional title for the forked session; defaults to `"Fork of <parent>"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Optional ACP cursor id (`session.cursor` event) to fork from an earlier message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_id: Option<String>,
    /// How to initialize the forked session's workspace files.
    #[serde(default)]
    pub files: ForkFilesMode,
}

/// `session.handoff` (protocol 35).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionHandoffParams {
    pub session_id: String,
    /// The agent that carries the session on.
    pub agent: AgentKind,
    /// Its [`AgentProfile`], as in `session.create`: omitted, or the agent's
    /// own name, for the default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SessionListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// Keep sending `session.changed` notifications after the snapshot
    /// (archived sessions included, so clients can drop them).
    #[serde(default)]
    pub watch: bool,
    /// List the archived sessions instead of the others.
    #[serde(default)]
    pub archived: bool,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionCreateParams {
    pub workspace_id: String,
    pub agent: AgentKind,
    /// Run as this [`AgentProfile`] of `agent` (from `host.info`'s
    /// `agents[].profile_id`). Omitted, or the agent's own name: the default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Start it from this [`crate::Note`] (protocol 9), in the note's
    /// workspace: the note lists the session, opens again if it was done, and
    /// is marked done when the session is archived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionPromptParams {
    pub session_id: String,
    /// Client-generated id; the same id twice produces one prompt.
    pub prompt_id: String,
    /// May be empty when there are attachments.
    pub text: String,
    /// Attachment ids from `upload.finish`, given to the agent with the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionPromptResult {
    pub seq: i64,
    /// False when this prompt id had already been accepted.
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionRef {
    pub session_id: String,
}

/// A message still waiting for the agent, by its `prompt` event's seq.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionPromptRemoveParams {
    pub session_id: String,
    pub prompt_seq: i64,
}

/// `session.edit_preview` (protocol 30).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionEditPreviewParams {
    pub session_id: String,
    pub prompt_seq: i64,
}

/// What a client needs before submitting an in-place prompt edit (protocol 30).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionEditPreview {
    /// Whether this sent prompt can be rewound and edited in-place.
    pub can_edit: bool,
    /// Why it cannot be edited, when `can_edit` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether a pre-turn git file checkpoint exists for this prompt.
    #[serde(default)]
    pub has_checkpoint: bool,
    /// Whether workspace files (tracked, untracked, or HEAD) changed since the checkpoint.
    #[serde(default)]
    pub files_changed: bool,
    /// Number of files differing from the checkpoint.
    #[serde(default)]
    pub changed_files: usize,
}

/// `session.edit_prompt` (protocol 30).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionEditPromptParams {
    pub session_id: String,
    /// The sent `prompt` event's `seq` to rewind and replace.
    pub prompt_seq: i64,
    /// Client-generated idempotency key for the replacement prompt.
    pub prompt_id: String,
    /// Replacement prompt text (may be empty when attachments are present).
    pub text: String,
    /// Attachment ids (newly uploaded or already kept on the session).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Restore the worktree files back to the prompt's pre-turn git checkpoint.
    #[serde(default)]
    pub restore_files: bool,
}

/// Most messages that can wait for the agent in one session.
pub const MAX_QUEUED_PROMPTS: usize = 20;


/// `session.allow_host` (protocol 24).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionAllowHostParams {
    pub session_id: String,
    pub host: String,
    /// 443 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

