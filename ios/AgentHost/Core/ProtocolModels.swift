import CoreGraphics
import Foundation

/// Method and notification names, exactly as in `crates/proto/src/methods.rs`.
/// Only the methods a phone may call are listed (the host refuses the rest
/// with a capability error).
enum RPC {
    static let hostInfo = "host.info"
    static let workspaceList = "workspace.list"
    static let sessionList = "session.list"
    static let sessionGet = "session.get"
    static let sessionCreate = "session.create"
    static let sessionPrompt = "session.prompt"
    static let sessionCancel = "session.cancel"
    /// Take back a message that is still waiting for the agent (protocol 15):
    /// `{session_id, prompt_seq}`. Refused once the agent has it.
    static let sessionPromptRemove = "session.prompt_remove"
    /// Send the waiting messages of a session whose queue is held back
    /// (`SessionInfo.queuePaused`, protocol 15).
    static let sessionQueueResume = "session.queue_resume"
    static let sessionEnd = "session.end"
    /// Hide a session from the list (ending it first if live), and back.
    static let sessionArchive = "session.archive"
    static let sessionUnarchive = "session.unarchive"
    /// Start an ended, failed or archived session again with its
    /// conversation (protocol 20); an archived one is unarchived first.
    static let sessionResume = "session.resume"
    static let resumeProtocolVersion: UInt32 = 20
    /// Carry a session on with another agent or login (protocol 35):
    /// `{session_id, agent, profile_id?}`, returns the session, starting.
    /// Same files, branch and waiting messages; the new agent has a
    /// conversation of its own and is told what came before. Refused while
    /// a turn runs.
    static let sessionHandoff = "session.handoff"
    static let handoffProtocolVersion: UInt32 = 35
    /// Give a session a title of its own (`title` nil or blank clears it).
    static let sessionRename = "session.rename"
    /// `MAX_SESSION_TITLE` in `crates/proto`: the longest title, in characters.
    static let maxSessionTitle = 120
    /// Change one of the agent's session settings (model, effort, …).
    static let sessionSetConfig = "session.set_config"
    /// Ask a side question (`/btw`) in a fork of the conversation.
    static let sessionSideAsk = "session.side_ask"
    /// Fork a session into a new standalone session (protocol 28).
    static let sessionFork = "session.fork"
    /// Inspect worktree dirty state and checkpoint availability before forking (protocol 28).
    static let sessionForkPreview = "session.fork_preview"
    static let forkProtocolVersion: UInt32 = 28
    /// Check whether a sent prompt can be edited in-place and if workspace files changed (protocol 30).
    static let sessionEditPreview = "session.edit_preview"
    /// Rewind a session to before a sent prompt and send the edited prompt in-place (protocol 30).
    static let sessionEditPrompt = "session.edit_prompt"
    static let editPromptProtocolVersion: UInt32 = 30
    /// The host's connectors (names and icons, for approvals).
    static let connectorList = "connector.list"
    /// The login new sessions in a workspace start with.
    static let workspaceSetDefaultAgent = "workspace.set_default_agent"
    static let eventsSubscribe = "events.subscribe"
    static let eventsUnsubscribe = "events.unsubscribe"
    static let approvalList = "approval.list"
    static let approvalRespond = "approval.respond"
    /// How much a session asks first (protocol 22): `{session_id, mode,
    /// confirmed}`, returns the session. The first Run Everything on a host
    /// is refused with `errorConfirmationRequired` until it comes with
    /// `confirmed`.
    static let sessionSetApprovalMode = "session.set_approval_mode"
    static let approvalModeProtocolVersion: UInt32 = 22
    /// Let one session reach a host it was refused (protocol 24):
    /// `{session_id, host, port}`, returns the session. Hosts on protocol 24
    /// also ask before refusing (an approval with `tool` `network`).
    static let sessionAllowHost = "session.allow_host"
    static let networkApprovalProtocolVersion: UInt32 = 24
    /// `codes::CONFIRMATION_REQUIRED` in `crates/proto`: show the warning,
    /// then ask again with `confirmed`.
    static let errorConfirmationRequired: Int64 = -32007
    static let deviceList = "device.list"
    /// New workspaces inside the project folders the desktop allows.
    static let projectBrowse = "project.browse"
    static let projectCreate = "project.create"

    // Notifications (host -> client)
    static let nEvent = "event"
    static let nSessionDelta = "session.delta"
    static let nSessionChanged = "session.changed"
    static let nDeviceRevoked = "device.revoked"

    /// Hosts on this protocol version or newer take attachments
    /// (`upload.*`, `session.prompt` `attachments`) and voice input (`voice.*`).
    static let mediaProtocolVersion: UInt32 = 2
    /// `session.prompt` takes at most this many attachments.
    static let maxAttachments = 10
    /// A file kept by the host (an image sent with a prompt, a file the
    /// agent sent), read back in pieces.
    static let attachmentRead = "attachment.read"
    /// Hosts on this protocol version or newer keep the images sent with
    /// prompts, so the transcript can show them again (`attachment.read`).
    static let imageProtocolVersion: UInt32 = 7
    /// The largest file `RemoteClient.uploadFile` sends.
    static let maxUploadBytes: Int64 = 25 * 1024 * 1024
}

/// Event types, as in `EventType` in `crates/proto/src/types/event.rs`.
enum EventKind {
    static let sessionState = "session.state"
    static let prompt = "prompt"
    static let agentMessage = "agent.message"
    static let agentThought = "agent.thought"
    static let toolCall = "tool.call"
    static let toolResult = "tool.result"
    static let approvalRequested = "approval.requested"
    static let approvalResolved = "approval.resolved"
    static let netDenied = "net.denied"
    static let turnEnd = "turn.end"
    /// `{side_id, text}`: a side question (`/btw`) was asked.
    static let sideQuestion = "side.question"
    /// `{side_id, text}`: its answer (streamed as `session.delta` with `side_id`).
    static let sideMessage = "side.message"
    /// `{side_id, stop_reason, error?}`: the side answer is complete.
    static let sideEnd = "side.end"
    /// `{parent_tool_call_id, text}`: what a subagent said (not part of
    /// the main reply). Its tool calls are `tool.call`/`tool.result` with
    /// `parent_tool_call_id`.
    static let subagentMessage = "subagent.message"
    /// A file the agent sent the user (`AgentFileInfo`): a screenshot, a
    /// report, a recording of its browser tab. Protocol 13 and newer.
    static let agentFile = "agent.file"
    /// `{prompt_seq, prompt_id, reason}`: a message that was waiting for the
    /// agent will not be sent. `reason`: `stopped` (the turn was stopped),
    /// `removed` (its sender took it back) or `ended`. Protocol 15.
    static let promptDropped = "prompt.dropped"
    /// `{cursor_id, cutoff_seq, can_fork, has_checkpoint?, prompt_seq?}`: a
    /// forkable conversation position reported by the agent (protocol 28).
    static let sessionCursor = "session.cursor"
    /// `{cutoff_seq, replaced_prompt_seq, restored_files}`: the session was
    /// rewound in-place to edit an earlier prompt (protocol 30).
    static let sessionRewound = "session.rewound"
    /// `{from: {agent, profile_id?, name}, to: {agent, profile_id?, name},
    /// device}`: the session was handed to another agent or login
    /// (`session.handoff`, protocol 35). What follows is the new agent's.
    static let agentChanged = "agent.changed"
    /// Structured untrusted agent choice requested (`agenthost__ask_decision`, protocol 37).
    static let decisionRequested = "decision.requested"
    /// How an agent choice ended (protocol 37).
    static let decisionResolved = "decision.resolved"
    /// A batch of spatial review pins was compiled and sent (protocol 37).
    static let reviewPinApplied = "review_pin.applied"
}

/// `SessionState` values.
enum SessionStateName {
    static let created = "created"
    static let starting = "starting"
    static let idle = "idle"
    static let running = "running"
    static let waitingApproval = "waiting_approval"
    static let ended = "ended"
    static let failed = "failed"

    static func isTerminal(_ s: String) -> Bool { s == ended || s == failed }
    static func isBusy(_ s: String) -> Bool { s == running || s == waitingApproval }

    /// The status shown for a session state (see `SessionStatus`).
    static func label(_ s: String) -> String {
        SessionStatus(state: s).label
    }
}

/// The one status vocabulary, the same in the list and the session:
/// Working (spinner), Needs you (orange), Failed (red), Your turn (tint
/// dot: the agent finished its turn and waits for you), Ended (grey).
enum SessionStatus: Equatable {
    case working
    case needsYou
    case failed
    case yourTurn
    case ended

    init(state: String) {
        switch state {
        case SessionStateName.created, SessionStateName.starting, SessionStateName.running: self = .working
        case SessionStateName.waitingApproval: self = .needsYou
        case SessionStateName.failed: self = .failed
        case SessionStateName.ended: self = .ended
        default: self = .yourTurn
        }
    }

    var label: String {
        switch self {
        case .working: return "Working"
        case .needsYou: return "Needs approval"
        case .failed: return "Failed"
        case .yourTurn: return "Your turn"
        case .ended: return "Ended"
        }
    }
}

func agentDisplayName(_ agent: String) -> String {
    switch agent {
    case "codex": return "Codex"
    case "claude": return "Claude Code"
    case "opencode": return "OpenCode"
    case "cursor": return "Cursor"
    case "antigravity": return "Antigravity CLI"
    case "gemini": return "Gemini CLI" // hosts before Antigravity replaced it
    case "fake": return "Fake agent"
    default: return agent
    }
}

func dateFromMillis(_ ms: Int64) -> Date {
    Date(timeIntervalSince1970: TimeInterval(ms) / 1000)
}

// MARK: - Models (field names as the host sends them)

struct SessionInfo: Codable, Identifiable, Hashable {
    var sessionId: String
    var workspaceId: String
    var agent: String
    /// The agent profile the session runs as (nil: the default login).
    var profileId: String?
    var state: String
    var stateReason: String?
    var title: String?
    var createdAt: Int64
    var updatedAt: Int64
    var lastSeq: Int64
    /// When it was archived (hidden from the list); archived sessions have
    /// ended. Absent on older hosts.
    var archivedAt: Int64? = nil
    /// The agent's own id for the conversation: nil when the agent never
    /// started, and then there is nothing for `session.resume` to pick up.
    var acpSessionId: String? = nil
    /// The session's own git worktree (sessions in a git workspace each work
    /// on a branch of their own). Absent on older hosts.
    var worktree: SessionWorktree? = nil
    /// The agent's settings (model, effort, …); nil or empty when it reports none.
    var configOptions: [SessionConfigOption]? = nil
    /// The agent answers side questions (`/btw`, `session.side_ask`).
    var sideQuestions: Bool? = nil
    /// The slash commands the agent takes in this session, its skills among
    /// them (protocol 21). Offered as you type "/" in the message box.
    var commands: [SessionCommand]? = nil
    /// The pull request the session opened (its newest). Absent on older hosts.
    var pullRequest: SessionPullRequest? = nil
    /// The automation this session is a run of (protocol 5).
    var automationId: String? = nil
    /// Messages are waiting and will not be sent by themselves: the turn
    /// before them did not finish, or the host restarted (protocol 15).
    /// `session.queue_resume` sends them.
    var queuePaused: Bool? = nil
    /// How much the session asks first, as the host sends it (`ask`,
    /// `ask_less`, `run_everything`; absent is `ask`, protocol 22). Kept
    /// as text so a mode this app doesn't know yet can't break decoding.
    var approvalModeRaw: String? = nil
    /// Hosts this session may reach besides its agent's and workspace's
    /// (`name:port`), allowed when it asked or after a refusal (protocol 24).
    var allowedHosts: [String]? = nil
    /// Where this session was forked from (`session.fork`, protocol 28).
    var forkedFrom: SessionForkOrigin? = nil

    var id: String { sessionId }
    /// Whether you already let this session reach `host` on `port`.
    func mayReach(_ host: String, port: Int64) -> Bool {
        let h = host.lowercased()
        return (allowedHosts ?? []).contains { $0 == "\(h):\(port)" || $0 == h }
    }
    var approvalMode: ApprovalMode { approvalModeRaw.flatMap(ApprovalMode.init(rawValue:)) ?? .ask }
    var runsEverything: Bool { approvalMode == .runEverything }
    var isQueueHeld: Bool { queuePaused ?? false }
    var isArchived: Bool { archivedAt != nil }
    var branch: String? { worktree.flatMap { $0.branch.isEmpty ? nil : $0.branch } }
    /// The branch without the host's "agenthost/" prefix ("fix-flaky-resume").
    var shortBranch: String? {
        guard let b = branch else { return nil }
        let prefix = "agenthost/"
        return b.hasPrefix(prefix) && b.count > prefix.count ? String(b.dropFirst(prefix.count)) : b
    }
    var canAskSideQuestions: Bool { sideQuestions ?? false }

    /// The setting the composer shows for a category (`model`, `thought_level`).
    func configOption(category: String) -> SessionConfigOption? {
        configOptions?.first { $0.category == category && !$0.options.isEmpty }
    }

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case workspaceId = "workspace_id"
        case profileId = "profile_id"
        case agent, state
        case stateReason = "state_reason"
        case title
        case createdAt = "created_at"
        case updatedAt = "updated_at"
        case lastSeq = "last_seq"
        case archivedAt = "archived_at"
        case acpSessionId = "acp_session_id"
        case worktree
        case configOptions = "config_options"
        case sideQuestions = "side_questions"
        case commands
        case pullRequest = "pull_request"
        case automationId = "automation_id"
        case queuePaused = "queue_paused"
        case approvalModeRaw = "approval_mode"
        case allowedHosts = "allowed_hosts"
        case forkedFrom = "forked_from"
    }
}

/// Where a forked session branched from (`SessionForkOrigin` in `crates/proto`).
struct SessionForkOrigin: Codable, Hashable {
    var sessionId: String
    var title: String?
    var branch: String?

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case title, branch
    }
}

/// Which workspace files a forked session starts with (`ForkFilesMode` in `crates/proto`).
enum ForkFilesMode: String, Codable, Hashable {
    case includeUncommitted = "include_uncommitted"
    case lastCommit = "last_commit"
    case checkpoint = "checkpoint"
}

/// `session.fork_preview` result (`SessionForkPreview` in `crates/proto`).
struct SessionForkPreviewModel: Codable, Hashable {
    var hasWorktree: Bool
    var branch: String?
    var uncommittedFiles: Int
    var untrackedFiles: Int
    var hasCheckpoint: Bool

    var hasDirtyFiles: Bool { uncommittedFiles + untrackedFiles > 0 }

    enum CodingKeys: String, CodingKey {
        case hasWorktree = "has_worktree"
        case branch
        case uncommittedFiles = "uncommitted_files"
        case untrackedFiles = "untracked_files"
        case hasCheckpoint = "has_checkpoint"
    }
}

/// `session.edit_preview` result (`SessionEditPreview` in `crates/proto`).
struct SessionEditPreviewModel: Codable, Hashable {
    var canEdit: Bool
    var reason: String?
    var hasCheckpoint: Bool
    var filesChanged: Bool
    var changedFiles: Int

    enum CodingKeys: String, CodingKey {
        case canEdit = "can_edit"
        case reason
        case hasCheckpoint = "has_checkpoint"
        case filesChanged = "files_changed"
        case changedFiles = "changed_files"
    }

    init(
        canEdit: Bool,
        reason: String? = nil,
        hasCheckpoint: Bool = false,
        filesChanged: Bool = false,
        changedFiles: Int = 0
    ) {
        self.canEdit = canEdit
        self.reason = reason
        self.hasCheckpoint = hasCheckpoint
        self.filesChanged = filesChanged
        self.changedFiles = changedFiles
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        canEdit = try c.decode(Bool.self, forKey: .canEdit)
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        hasCheckpoint = try c.decodeIfPresent(Bool.self, forKey: .hasCheckpoint) ?? false
        filesChanged = try c.decodeIfPresent(Bool.self, forKey: .filesChanged) ?? false
        changedFiles = try c.decodeIfPresent(Int.self, forKey: .changedFiles) ?? 0
    }
}

/// How much a session asks before the host's own tools and connectors'
/// write tools run (`ApprovalMode` in `crates/proto`).
enum ApprovalMode: String, CaseIterable, Hashable {
    /// Everything that asks today asks.
    case ask
    /// Pushes (not force-pushes) and pull requests run without asking.
    case askLess = "ask_less"
    /// Nothing asks but force-pushes, logins and secrets (by default).
    case runEverything = "run_everything"

    var title: String {
        switch self {
        case .ask: return "Ask"
        case .askLess: return "Ask Less"
        case .runEverything: return "Run Everything"
        }
    }

    var subtitle: String? {
        switch self {
        case .ask: return nil
        case .askLess: return "Pushes, PRs and allowed commands run"
        case .runEverything: return "Only force-push, logins and secrets ask"
        }
    }
}

struct SessionPullRequest: Codable, Hashable {
    var number: Int
    var url: String
}

struct SessionWorktree: Codable, Hashable {
    var path: String
    var branch: String
}

/// A slash command an agent takes (ACP `available_commands_update`): one of
/// its own, or a skill the session has.
struct SessionCommand: Codable, Hashable {
    /// Without the slash: `review`, `project:release`.
    var name: String
    var description: String?
    /// What to type after it, when it takes something: `[file]`.
    var hint: String?
}

/// One of an agent's session settings (ACP `configOptions`, `select` kind).
struct SessionConfigOption: Codable, Hashable, Identifiable {
    var id: String
    var name: String
    var description: String?
    /// `model`, `thought_level` (effort), `mode`, …
    var category: String?
    var currentValue: String
    var options: [SessionConfigValue]

    var currentName: String {
        options.first { $0.value == currentValue }?.name ?? currentValue
    }

    enum CodingKeys: String, CodingKey {
        case id, name, description, category, options
        case currentValue = "current_value"
    }
}

struct SessionConfigValue: Codable, Hashable, Identifiable {
    var value: String
    var name: String
    var description: String?

    var id: String { value }
}

/// What the app needs of a connector (`connector.list`): its name and icon.
struct ConnectorInfo: Codable, Identifiable, Hashable {
    var connectorId: String
    var name: String
    /// A `data:image/png;base64,…` URL.
    var icon: String?

    var id: String { connectorId }

    enum CodingKeys: String, CodingKey {
        case connectorId = "connector_id"
        case name, icon
    }
}

/// `session.side_ask` result.
struct SideAskResultModel: Codable {
    var sideId: String

    enum CodingKeys: String, CodingKey {
        case sideId = "side_id"
    }
}

/// One side conversation (`/btw`), built from the session's `side.*` events.
struct SideConversation: Identifiable, Equatable {
    struct Turn: Equatable {
        var question: String
        var answer = ""
        /// `side.end` arrived for this question.
        var done = false
        var error: String?
        /// Sent from this phone, not yet seen as `side.question`.
        var pending = false
    }

    var id: String
    var turns: [Turn]

    /// The first question, for the tab.
    var title: String { turns.first?.question ?? "Side question" }
    var isAnswering: Bool { turns.last.map { !$0.done && $0.error == nil } ?? false }
}

/// Side conversations from a session's events, oldest first.
func buildSideConversations(_ events: [HostEvent]) -> [SideConversation] {
    var list: [SideConversation] = []
    var index: [String: Int] = [:]
    for e in events {
        guard e.type.hasPrefix("side."), let sid = e.payload["side_id"].string else { continue }
        let text = e.payload["text"].string ?? ""
        switch e.type {
        case EventKind.sideQuestion:
            if let i = index[sid] {
                list[i].turns.append(.init(question: text))
            } else {
                index[sid] = list.count
                list.append(SideConversation(id: sid, turns: [.init(question: text)]))
            }
        case EventKind.sideMessage:
            guard let i = index[sid], !list[i].turns.isEmpty else { continue }
            list[i].turns[list[i].turns.count - 1].answer += text
        case EventKind.sideEnd:
            guard let i = index[sid], !list[i].turns.isEmpty else { continue }
            let last = list[i].turns.count - 1
            list[i].turns[last].done = true
            let stop = e.payload["stop_reason"].string ?? "end_turn"
            if let err = e.payload["error"].string, !err.isEmpty {
                list[i].turns[last].error = err
            } else if stop == "error" || stop == "refusal" {
                list[i].turns[last].error = stop == "error" ? "The answer failed." : "The agent refused."
            }
        default:
            break
        }
    }
    return list
}

/// One subfolder from `project.browse`.
struct ProjectFolderInfo: Codable, Identifiable, Hashable {
    var name: String
    var path: String
    /// Set when the folder is already a workspace.
    var workspaceId: String?

    var id: String { path }

    enum CodingKeys: String, CodingKey {
        case name, path
        case workspaceId = "workspace_id"
    }
}

/// `project.browse`: the project folders (no `path`), or one folder's subfolders.
struct ProjectBrowseInfo: Codable, Hashable {
    var roots: [String]
    var path: String?
    var parent: String?
    var folders: [ProjectFolderInfo]
}

struct WorkspaceInfo: Codable, Identifiable, Hashable {
    var workspaceId: String
    var name: String
    var path: String
    var kind: String
    var createdAt: Int64
    /// The login new sessions here start with (set by the host on the first
    /// session; `defaultProfileId` nil: the agent's default login). Absent on
    /// older hosts.
    var defaultAgent: String? = nil
    var defaultProfileId: String? = nil

    var id: String { workspaceId }

    /// The built-in "Quick tasks": no project folder (a fresh one per session).
    var isQuickTasks: Bool { kind == "scratch" }

    enum CodingKeys: String, CodingKey {
        case workspaceId = "workspace_id"
        case name, path, kind
        case createdAt = "created_at"
        case defaultAgent = "default_agent"
        case defaultProfileId = "default_profile_id"
    }
}

struct AgentStatusInfo: Codable, Hashable, Identifiable {
    var agent: String
    var displayName: String
    var installed: Bool
    var version: String?
    var loggedIn: Bool
    var available: Bool
    var problem: String?
    var fix: String?
    /// This login can be signed in from the app (`agent.login_start`),
    /// logged in or not: a login that ran out still reads as logged in.
    var signIn: Bool? = nil
    /// Which login: the agent's name for its default one, or a profile id
    /// (absent on hosts before agent profiles).
    var profileId: String?
    /// "Work" for a profile; nil for the default login.
    var profileName: String?
    var configDir: String?

    var id: String { profileId ?? agent }

    /// "Claude Code" or "Claude Code · Work".
    var label: String {
        profileName.map { "\(displayName) · \($0)" } ?? displayName
    }

    enum CodingKeys: String, CodingKey {
        case agent
        case displayName = "display_name"
        case installed, version
        case loggedIn = "logged_in"
        case available, problem, fix
        case signIn = "sign_in"
        case profileId = "profile_id"
        case profileName = "profile_name"
        case configDir = "config_dir"
    }
}

struct SandboxHealthInfo: Codable, Hashable {
    var backend: String
    var ok: Bool
    var runtimeVersion: String?
    var problem: String?

    enum CodingKeys: String, CodingKey {
        case backend, ok
        case runtimeVersion = "runtime_version"
        case problem
    }
}

struct RelayStatusInfo: Codable, Hashable {
    var configured: Bool
    var connected: Bool
    var url: String?
    var error: String?
}

struct HostInfoModel: Codable, Hashable {
    var hostId: String
    var version: String
    var os: String
    var protocolVersion: UInt32
    var agents: [AgentStatusInfo]
    var sandbox: SandboxHealthInfo
    var relay: RelayStatusInfo

    enum CodingKeys: String, CodingKey {
        case hostId = "host_id"
        case version, os
        case protocolVersion = "protocol_version"
        case agents, sandbox, relay
    }
}

struct HostEvent: Codable, Identifiable, Hashable {
    var sessionId: String
    var seq: Int64
    var type: String
    var payload: JSONValue
    var ts: Int64

    var id: Int64 { seq }

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case seq, type, payload, ts
    }
}

struct SessionDeltaModel: Codable {
    var sessionId: String
    var kind: String
    var text: String
    /// The side conversation a `side.message` chunk belongs to.
    var sideId: String?

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case sideId = "side_id"
        case kind, text
    }
}

struct PendingApprovalModel: Codable, Identifiable, Hashable {
    var approvalId: String
    var sessionId: String
    var connectorId: String
    var connectorName: String
    var tool: String
    var arguments: JSONValue
    var requestedAt: Int64
    var expiresAt: Int64
    /// The host's one-line description, when it has one ("Install
    /// agent-desktop 1.3.1 with npm, on this computer").
    var summary: String?

    var id: String { approvalId }

    /// An agent asking to install a tool on the computer (the host's own
    /// tool, not a connector): runs as the user, outside the sandbox.
    var isInstall: Bool { connectorId == "agenthost" }
    /// The sandbox asking to reach a host it may not (protocol 24): its
    /// connection waits for the answer. Allow is for this session only.
    var isNetwork: Bool { connectorId == "agenthost" && tool == "network" }
    var networkHost: String { arguments["host"].string ?? "" }
    var networkPort: Int64 { arguments["port"].int ?? 443 }
    /// "auth.openai.com", or "example.com:8443" off the usual port.
    var networkTarget: String { networkPort == 443 ? networkHost : "\(networkHost):\(networkPort)" }
    /// The card's symbol.
    var symbolName: String { isNetwork ? "globe" : (isAutomationProposal ? "clock" : "terminal") }

    private func argument(_ key: String) -> String? {
        guard case let .object(o) = arguments else { return nil }
        return o[key]?.string
    }

    /// The exact command an install runs; nil when the request runs none (an
    /// automation without a check).
    var command: String? { argument("command").flatMap { $0.isEmpty ? nil : $0 } }
    /// Only the desktop may approve it (protocol 26): what is asked for keeps
    /// working after the session, like an automation with a check. Denying
    /// works from anywhere.
    var desktopOnly: Bool {
        guard case let .object(o) = arguments else { return false }
        return o["desktop_only"]?.bool ?? false
    }
    /// An agent asks to create an automation (`agenthost__create_automation`).
    var isAutomationProposal: Bool { connectorId == "agenthost" && tool == "create_automation" }
    /// Why the agent asks.
    var reason: String? { argument("reason").flatMap { $0.isEmpty ? nil : $0 } }
    /// What the approve button does ("Install", "Push"); older hosts only
    /// ever asked to install.
    var approveLabel: String { argument("approve_label") ?? (isNetwork ? "Allow" : "Install") }
    /// What to watch for before approving.
    var note: String {
        if isNetwork {
            return "Anything this session sends there leaves your computer. Allow it only for a service you expected the agent to use. To allow it in every session, add it to the workspace on the desktop."
        }
        return argument("note") ?? "The package manager may run the package's install scripts with your permissions. Install only what you expected."
    }
    /// What will be posted, e.g. a pull request's description.
    var details: String? { argument("details").flatMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0 } }
    /// What the details are ("Description" of a pull request, "Input" a command reads).
    var detailsLabel: String { argument("details_label") ?? "Description" }
    /// The sheet's title ("Install a Tool?", "Push to GitHub?").
    var askTitle: String { argument("ask_title") ?? (isNetwork ? "Reach \(networkTarget)?" : "Install a Tool?") }

    /// One line for lists and banners.
    var listLine: String { summary ?? "\(connectorName) · \(tool)" }

    enum CodingKeys: String, CodingKey {
        case approvalId = "approval_id"
        case sessionId = "session_id"
        case connectorId = "connector_id"
        case connectorName = "connector_name"
        case tool, arguments, summary
        case requestedAt = "requested_at"
        case expiresAt = "expires_at"
    }
}

struct DeviceModel: Codable, Identifiable, Hashable {
    var deviceId: String
    var name: String
    var capabilities: [String]
    var createdAt: Int64
    var lastSeenAt: Int64?
    var revokedAt: Int64?

    var id: String { deviceId }

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case name, capabilities
        case createdAt = "created_at"
        case lastSeenAt = "last_seen_at"
        case revokedAt = "revoked_at"
    }
}

struct PromptResultModel: Codable {
    var seq: Int64
    var accepted: Bool
}

/// A file uploaded to the host for a prompt (`upload.finish` result, and the
/// entries of a `prompt` event's `attachments`).
struct AttachmentInfo: Codable, Hashable, Identifiable {
    var attachmentId: String
    var name: String
    var mime: String
    var size: Int64

    var id: String { attachmentId }
    var isImage: Bool { mime.hasPrefix("image/") }

    enum CodingKeys: String, CodingKey {
        case attachmentId = "attachment_id"
        case name, mime, size
    }

    /// One attachment object (`{attachment_id, name, mime, size}`).
    static func one(from item: JSONValue) -> AttachmentInfo? {
        guard let id = item["attachment_id"].string else { return nil }
        return AttachmentInfo(
            attachmentId: id,
            name: item["name"].string ?? "Attachment",
            mime: item["mime"].string ?? "application/octet-stream",
            size: item["size"].int ?? 0
        )
    }

    /// The `attachments` array of an event payload. Read field by field
    /// because `JSONValue` keeps numbers as `Double`.
    static func list(from value: JSONValue) -> [AttachmentInfo] {
        guard case let .array(items) = value else { return [] }
        return items.compactMap(AttachmentInfo.one(from:))
    }
}

/// A file the agent sent (`agent.file` payload). Its bytes, and the
/// poster's, come from `attachment.read` with the event's session.
struct AgentFileInfo: Hashable {
    enum Kind: String {
        /// A file from the agent's folder.
        case file
        /// A recording of the agent's browser tab (MP4, H.264), with a poster.
        case recording
    }

    var attachment: AttachmentInfo
    var kind: Kind
    var caption: String?
    /// A still (JPEG) shown for a video before it plays.
    var poster: AttachmentInfo?
    var durationMs: Int64?
    /// The picture's or video's size in pixels.
    var width: Int64?
    var height: Int64?
    var toolCallId: String?

    var isVideo: Bool { kind == .recording || attachment.mime.hasPrefix("video/") }
    var isImage: Bool { !isVideo && attachment.isImage }

    /// The pixel size, when the host sent one.
    var pixelSize: CGSize? {
        guard let w = width, let h = height, w > 0, h > 0 else { return nil }
        return CGSize(width: CGFloat(w), height: CGFloat(h))
    }

    init?(payload p: JSONValue) {
        guard let a = AttachmentInfo.one(from: p["attachment"]) else { return nil }
        attachment = a
        kind = Kind(rawValue: p["kind"].string ?? "") ?? .file
        let text = p["caption"].string?.trimmingCharacters(in: .whitespacesAndNewlines)
        caption = (text?.isEmpty ?? true) ? nil : text
        poster = AttachmentInfo.one(from: p["poster"])
        durationMs = p["duration_ms"].int
        width = p["width"].int
        height = p["height"].int
        toolCallId = p["tool_call_id"].string
    }
}

/// A piece of a sent image (`attachment.read`): `data` is base64, empty at the end.
struct AttachmentReadResult: Decodable {
    var name: String
    var mime: String
    var size: Int
    var offset: Int
    var data: String
}

/// "1.2 MB", for attachment sizes.
func formatBytes(_ bytes: Int64) -> String {
    ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
}

struct SubscribeResultModel: Codable {
    var subscriptionId: String
    var replayed: Int

    enum CodingKeys: String, CodingKey {
        case subscriptionId = "subscription_id"
        case replayed
    }
}

// MARK: - Errors from the Rust layer

extension AgentHostError {
    /// Text suitable for showing to the user.
    var userMessage: String {
        let k = protocolConstants()
        switch self {
        case let .Rpc(code, detail, _):
            if code == k.errorCapabilityDenied {
                return "This phone is not allowed to do that. Use the desktop app. (\(detail))"
            }
            if code == k.errorUpdateRequired {
                return "Update required: this app is older than the host. (\(detail))"
            }
            return detail
        case let .Closed(code, reason):
            if code == k.closeDeviceRevoked { return "This device was removed." }
            if code == k.closeHostOffline { return "The host is offline." }
            if code == k.closeNotAllowed {
                return "Not allowed: this device is unknown to the host, or the pairing code was already used or has expired."
            }
            return reason.isEmpty ? "Connection closed (\(code))." : reason
        case let .Pairing(detail):
            return "Pairing failed: \(detail)"
        case let .InvalidInput(detail):
            return detail
        case let .Transport(detail):
            return "Connection failed: \(detail)"
        case .NotConnected:
            return "Not connected."
        }
    }
}

func userMessage(for error: Error) -> String {
    if let e = error as? AgentHostError { return e.userMessage }
    return error.localizedDescription
}
