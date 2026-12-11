#if DEBUG
import Foundation
import UIKit

/// Sample data for screenshots, matching the designs. DEBUG builds only.
///
///     -AgentHostDemo                      sessions list, no pairing, no network
///     -AgentHostDemoScreen <screen>       session | dictating | new | new-login | picker |
///                                         settings | archived | archived-session |
///                                         pair | side | config | paste |
///                                         quick | plain | btw | slash | subagents |
///                                         notifications | pair-notifications |
///                                         pair-apns-key | automations | automation |
///                                         automation-webhook | automation-new |
///                                         notes | note | note-new | files
///     -AgentHostDemoInstall               the waiting approval is a tool install
///     -AgentHostDemoModelSheet            the session opens with "Select model" shown
///     -AgentHostDemoTitleMenu             the session opens with its title menu open
///     -AgentHostDemoRename                the session opens with "Rename Session" shown
///     -AgentHostDemoSubagent done|running the `subagents` screen opens that subagent's sheet
struct DemoData {
    enum Screen: String {
        case sessions, session, dictating, new, picker, settings, pair, archived
        /// New session with a login other than the workspace's default.
        case newLogin = "new-login"
        /// An archived session's transcript (read only, Unarchive).
        case archivedSession = "archived-session"
        /// The side questions sheet (`/btw`) with two conversations.
        case side
        /// A session with model, effort and fast mode in the composer.
        case config
        /// An image pasted into the composer (an attachment chip).
        case paste
        /// An untitled quick task (called "New session", no worktree).
        case quick
        /// An untitled session in a project without a worktree.
        case plain
        /// A side question (`/btw …`) being typed in the composer.
        case btw
        /// "/" typed in the composer: the agent's commands and skills.
        case slash
        /// A turn with two subagents in parallel: one done, one running.
        case subagents
        /// The host's screen, streaming (plays `DemoScreen.h264`).
        case screen
        /// Choosing what to show before the stream starts.
        case screenPicker = "screen-picker"
        /// Settings → Notifications, on, sent through the relay.
        case notifications
        /// Settings → Notifications, on, for a build no relay sends for and
        /// a host without an APNs key (nothing can be sent).
        case notificationsOwnKey = "notifications-own-key"
        /// The pairing flow's "Turn On Notifications?" step.
        case pairNotifications = "pair-notifications"
        /// Its "Add Your APNs Key" step (the host has no key yet).
        case pairAPNsKey = "pair-apns-key"
        /// Settings → Automations.
        case automations
        /// A schedule automation with its runs.
        case automation
        /// A Sentry webhook automation (read-only trigger on a phone).
        case automationWebhook = "automation-webhook"
        /// The New Automation sheet.
        case automationNew = "automation-new"
        /// Notes: three open in two workspaces (one with a session), one done.
        case notes
        /// One note, with the session started from it.
        case note
        /// The New Note sheet over Notes.
        case noteNew = "note-new"
        /// Files from the agent: a recording, an image and a log.
        case files
        /// Mobile Usage Limits screen (daily/5h & weekly provider quotas).
        case limits
    }

    /// `push.status` for a screen: this iPhone registered through the relay
    /// on `notifications`, with its own token and no host key on
    /// `notifications-own-key`, not registered otherwise.
    func pushStatus(for screen: Screen) -> PushStatusModel {
        guard screen == .notifications || screen == .notificationsOwnKey else { return PushStatusModel(configured: false) }
        let device = PushDeviceModel(
            deviceId: "demo-iphone", name: deviceName, environment: "sandbox",
            prefs: PushPrefsModel(), registeredAt: Int64(Date().timeIntervalSince1970 * 1000) - 86_400_000,
            lastError: nil,
            gateway: screen == .notifications ? "https://relay.example.workers.dev" : nil)
        return PushStatusModel(configured: false, thisDevice: device)
    }

    var screen: Screen
    var hostName = "workstation"
    var deviceName = "Nico's iPhone"
    var hostInfo: HostInfoModel
    var workspaces: [WorkspaceInfo]
    var sessions: [SessionInfo]
    var archived: [SessionInfo]
    var approvals: [PendingApprovalModel]
    var transcripts: [String: Transcript]
    var connectors: [ConnectorInfo] = []
    var automations: [AutomationModel] = []
    var notes: [NoteModel] = []
    var usageQuotas: UsageQuotasReportModel = UsageQuotasReportModel()
    var screenStatus = ScreenStatusModel(
        policy: ScreenPolicyModel(enabled: true, allowControl: true),
        installed: true,
        modes: [
            ScreenModeInfoModel(mode: ScreenModeName.desktop, available: true, detail: "Hyprland (wayland-1)"),
            ScreenModeInfoModel(mode: ScreenModeName.browser, available: true, detail: "chromium in a separate 1280x800 desktop"),
        ],
        outputs: [
            ScreenOutputModel(name: "DP-1", description: "Dell Inc. DELL U2720Q", width: 3840, height: 2160, focused: false),
            ScreenOutputModel(name: "DP-2", description: "LG Electronics LG ULTRAGEAR", width: 2560, height: 1440, focused: true),
            ScreenOutputModel(name: "HDMI-A-1", description: "Samsung Odyssey", width: 1080, height: 1920, focused: false),
        ]
    )

    static let flakySession = "demo-flaky"
    static let quickSession = "demo-rust"
    static let archivedSession = "demo-quic"
    static let plainSession = "demo-notes-tidy"
    static let subagentSession = "demo-audit"
    static let filesSession = "demo-signup"
    static let upgradeSession = "demo-upgrade"
    static let upgradeAutomation = "auto-upgrade"
    static let sentryAutomation = "auto-sentry"
    static let maintenanceAutomation = "auto-maintenance"
    static let rateLimitNote = "note-rate"

    /// The screen asked for on the command line (nil without `-AgentHostDemo`).
    static var requestedScreen: Screen? {
        let args = ProcessInfo.processInfo.arguments
        guard args.contains("-AgentHostDemo") else { return nil }
        if let i = args.firstIndex(of: "-AgentHostDemoScreen"), i + 1 < args.count {
            return Screen(rawValue: args[i + 1]) ?? .sessions
        }
        return .sessions
    }

    /// `-AgentHostDemoLandscape`: the screen viewer turns landscape.
    static var landscape: Bool {
        requestedScreen != nil && ProcessInfo.processInfo.arguments.contains("-AgentHostDemoLandscape")
    }

    /// `-AgentHostDemoModelSheet`: the session screen opens the model sheet.
    static var opensModelSheet: Bool {
        requestedScreen != nil && ProcessInfo.processInfo.arguments.contains("-AgentHostDemoModelSheet")
    }

    /// `-AgentHostDemoTitleMenu`: the session screen opens its title menu.
    static var opensTitleMenu: Bool {
        requestedScreen != nil && ProcessInfo.processInfo.arguments.contains("-AgentHostDemoTitleMenu")
    }

    /// `-AgentHostDemoRename`: the session screen asks for a new title.
    static var opensRename: Bool {
        requestedScreen != nil && ProcessInfo.processInfo.arguments.contains("-AgentHostDemoRename")
    }

    /// `-AgentHostDemoSubagent done|running`: the call id of the subagent
    /// whose sheet the `subagents` screen opens.
    static var opensSubagent: String? {
        guard requestedScreen == .subagents else { return nil }
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: "-AgentHostDemoSubagent"), i + 1 < args.count else { return nil }
        return args[i + 1] == "done" ? "agent-auth" : "agent-perf"
    }

    /// The draft on the `btw` screen.
    static let sideDraft = "/btw does the relay crate's MSRV allow async closures?"

    static func fromLaunchArguments() -> DemoData? {
        guard let screen = requestedScreen else { return nil }
        return DemoData(screen: screen)
    }

    init(screen: Screen) {
        self.screen = screen
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let min: Int64 = 60_000

        hostInfo = HostInfoModel(
            hostId: "host-demo",
            version: "0.1.0",
            os: "Linux",
            protocolVersion: RPC.usageQuotasProtocolVersion,
            agents: [
                Self.agent("claude", "Claude Code", profile: ("claude-work", "Work"), dir: "~/.claude-work"),
                Self.agent("claude", "Claude Code", profile: ("claude-personal", "Personal"), dir: "~/.claude-p"),
                Self.agent("codex", "Codex"),
                Self.agent("opencode", "OpenCode"),
                Self.agent("antigravity", "Antigravity CLI", loggedIn: false),
            ],
            sandbox: SandboxHealthInfo(backend: "podman", ok: true, runtimeVersion: "5.2.1", problem: nil),
            relay: RelayStatusInfo(configured: true, connected: true, url: "wss://agenthost-relay.example.net", error: nil)
        )

        workspaces = [
            WorkspaceInfo(workspaceId: "ws-quick", name: "Quick tasks", path: "", kind: "scratch", createdAt: now,
                          defaultAgent: "claude", defaultProfileId: "claude-personal"),
            WorkspaceInfo(workspaceId: "ws-relay", name: "relay", path: "/home/nico/Code/relay", kind: "project", createdAt: now,
                          defaultAgent: "claude", defaultProfileId: "claude-work"),
            WorkspaceInfo(workspaceId: "ws-notes", name: "notes", path: "/home/nico/notes", kind: "project", createdAt: now,
                          defaultAgent: "claude"),
        ]

        func session(_ id: String, _ ws: String, _ agent: String, _ profile: String?, _ state: String,
                     _ title: String?, ago: Int64, lastSeq: Int64 = 0, reason: String? = nil,
                     archivedAgo: Int64? = nil) -> SessionInfo {
            SessionInfo(sessionId: id, workspaceId: ws, agent: agent, profileId: profile, state: state,
                        stateReason: reason, title: title, createdAt: now - ago * min - 10 * min,
                        updatedAt: now - ago * min, lastSeq: lastSeq,
                        archivedAt: archivedAgo.map { now - $0 * min })
        }
        let claudeConfig = [
            SessionConfigOption(
                id: "model", name: "Model", description: nil, category: "model", currentValue: "default",
                options: [
                    SessionConfigValue(value: "default", name: "Default (recommended)",
                                       description: "Opus 4.5 for complex work, Sonnet 4.5 otherwise"),
                    SessionConfigValue(value: "opus", name: "Opus 4.5", description: "Most capable for complex work"),
                    SessionConfigValue(value: "sonnet", name: "Sonnet 4.5", description: "Best for everyday tasks"),
                    SessionConfigValue(value: "haiku", name: "Haiku 4.5", description: "Fastest for quick answers"),
                ]),
            SessionConfigOption(
                id: "effort", name: "Effort", description: nil, category: "thought_level", currentValue: "high",
                options: [
                    SessionConfigValue(value: "low", name: "Low", description: nil),
                    SessionConfigValue(value: "medium", name: "Medium", description: nil),
                    SessionConfigValue(value: "high", name: "High", description: nil),
                    SessionConfigValue(value: "max", name: "Max", description: nil),
                ]),
            SessionConfigOption(
                id: "fast", name: "Fast mode", description: "Faster output from the same model, at a higher cost.",
                category: "model_config", currentValue: "on",
                options: [
                    SessionConfigValue(value: "on", name: "On", description: nil),
                    SessionConfigValue(value: "off", name: "Off", description: nil),
                ]),
            SessionConfigOption(
                id: "mode", name: "Mode", description: nil, category: "mode", currentValue: "default",
                options: [SessionConfigValue(value: "default", name: "Default", description: nil)]),
        ]
        // Claude Code's commands as ACP reports them: its own, the project's skills and yours.
        let claudeCommands = [
            ("compact", "Free up context by summarising the conversation so far"),
            ("context", "Show what is using the context window"),
            ("review", "Review a pull request"),
            ("security-review", "Review the changes on this branch for security problems"),
            ("project:release", "Cut a release: bump versions, write the changelog, tag"),
            ("project:relay-deploy", "Deploy the relay worker and check it answers"),
            ("skills:frontend-design", "Build distinctive, production-grade interfaces"),
            ("skills:seo-audit", "Audit a page for search: titles, structure, speed"),
        ].map { SessionCommand(name: $0.0, description: $0.1, hint: nil) }
        func live(_ s: SessionInfo, branch: String? = nil, pullRequest: Int? = nil,
                  mode: ApprovalMode = .ask) -> SessionInfo {
            var s = s
            s.approvalModeRaw = mode == .ask ? nil : mode.rawValue
            if let branch {
                s.worktree = SessionWorktree(path: "/home/nico/.agenthost/worktrees/\(branch)", branch: branch)
            }
            if let pullRequest {
                s.pullRequest = SessionPullRequest(number: pullRequest, url: "https://github.com/nico/relay/pull/\(pullRequest)")
            }
            if s.agent == "claude" {
                s.configOptions = claudeConfig
                s.sideQuestions = true
                s.commands = claudeCommands
            }
            return s
        }
        // The newest run of "Upgrade dependencies": open for follow-ups.
        var upgradeRun = live(session(Self.upgradeSession, "ws-relay", "claude", "claude-work", SessionStateName.idle,
                                      "Upgrade dependencies", ago: 4 * 24 * 60 + 9 * 60), branch: "agenthost/upgrade-deps")
        upgradeRun.automationId = Self.upgradeAutomation
        sessions = [
            // Untitled: called "New session".
            live(session(Self.quickSession, "ws-quick", "claude", "claude-personal", SessionStateName.idle,
                         nil, ago: 3, lastSeq: 4)),
            live(session(Self.flakySession, "ws-relay", "claude", "claude-work", SessionStateName.waitingApproval,
                         "Fix the flaky resume test", ago: 1, lastSeq: 10), branch: "agenthost/fix-flaky-resume"),
            live(session("demo-oauth", "ws-relay", "codex", "codex", SessionStateName.running,
                         "Add OAuth refresh", ago: 5), branch: "agenthost/oauth-refresh", mode: .runEverything),
            live(session("demo-review", "ws-relay", "opencode", "opencode", SessionStateName.idle,
                         "Review the relay worker", ago: 120), branch: "agenthost/review-relay-worker",
                 pullRequest: 48483),
            live(session(Self.subagentSession, "ws-relay", "claude", "claude-work", SessionStateName.running,
                         "Audit the relay worker", ago: 0, lastSeq: 19), branch: "audit-relay"),
            live(session(Self.filesSession, "ws-relay", "claude", "claude-work", SessionStateName.idle,
                         "Test the sign-up flow", ago: 2, lastSeq: 9), branch: "agenthost/signup-test"),
            // Untitled, no worktree (notes is not a git repository): called "notes".
            live(session(Self.plainSession, "ws-notes", "claude", "claude-personal", SessionStateName.idle,
                         nil, ago: 8, lastSeq: 2)),
            session("demo-import", "ws-notes", "claude", nil, SessionStateName.failed,
                    "Import old notes", ago: 50, reason: "The agent exited (code 1)"),
            session("demo-weekly", "ws-notes", "claude", nil, SessionStateName.ended,
                    "Weekly summary", ago: 26 * 60),
            upgradeRun,
        ]
        automations = Self.demoAutomations(now: now)
        notes = Self.demoNotes(now: now)
        archived = [
            session(Self.archivedSession, "ws-relay", "codex", "codex", SessionStateName.ended,
                    "Spike: QUIC transport", ago: 4 * 24 * 60, lastSeq: 3, archivedAgo: 3 * 24 * 60),
            session("demo-notes-old", "ws-notes", "claude", "claude-personal", SessionStateName.ended,
                    "Draft the release notes", ago: 9 * 24 * 60, archivedAgo: 8 * 24 * 60),
        ]

        let approval = PendingApprovalModel(
            approvalId: "demo-approval",
            sessionId: Self.flakySession,
            connectorId: "github",
            connectorName: "GitHub",
            tool: "create_issue",
            arguments: .object([
                "repo": .string("nico/relay"),
                "title": .string("Resume test: wait for the first event, not the state"),
                "body": .string("`wait_state` polls before the resumed session writes its first event."),
            ]),
            requestedAt: now - min,
            expiresAt: now + 9 * min + 30_000
        )
        approvals = [approval]
        connectors = [ConnectorInfo(connectorId: "github", name: "GitHub", icon: Self.demoIcon())]
        // -AgentHostDemoInstall: the agent asks to install a tool instead.
        if ProcessInfo.processInfo.arguments.contains("-AgentHostDemoInstall") {
            approvals = [PendingApprovalModel(
                approvalId: "demo-approval",
                sessionId: Self.flakySession,
                connectorId: "agenthost",
                connectorName: "AgentOS",
                tool: "install_tool",
                arguments: .object([
                    "command": .string("npm install --global agent-desktop@1.3.1"),
                    "manager": .string("npm"),
                    "package": .string("agent-desktop"),
                    "version": .string("1.3.1"),
                    "reason": .string("You asked me to set up agent-desktop so you can drive desktop apps from the terminal."),
                ]),
                requestedAt: now - min,
                expiresAt: now + 9 * min + 30_000,
                summary: "Install agent-desktop 1.3.1 with npm, on this computer"
            )]
        }

        // 14:02 today, for the prompt's time stamp.
        let start = Calendar.current.date(bySettingHour: 14, minute: 2, second: 0, of: Date()) ?? Date()
        let t0 = Int64(start.timeIntervalSince1970 * 1000)

        var flaky = Transcript(sessionId: Self.flakySession)
        let approvalPayload: JSONValue = .object([
            "approval_id": .string(approval.approvalId),
            "session_id": .string(approval.sessionId),
            "connector_id": .string(approval.connectorId),
            "connector_name": .string(approval.connectorName),
            "tool": .string(approval.tool),
            "arguments": approval.arguments,
            "requested_at": .number(Double(approval.requestedAt)),
            "expires_at": .number(Double(approval.expiresAt)),
        ])
        for e in [
            Self.event(Self.flakySession, 1, EventKind.prompt, t0, [
                "text": .string("The resume test fails about one run in ten on CI. Find out why and fix it."),
                "device": .string("Nico's iPhone"),
            ]),
            Self.event(Self.flakySession, 2, EventKind.agentThought, t0 + 3000, [
                "text": .string("Run the test first, then look at how the helper waits for state."),
            ]),
            Self.event(Self.flakySession, 3, EventKind.toolCall, t0 + 5000, [
                "tool_call_id": .string("call-1"), "name": .string("shell"), "source": .string("sandbox"),
                "arguments": .object(["command": .string("cargo test -p agenthost-host")]),
            ]),
            Self.event(Self.flakySession, 4, EventKind.toolResult, t0 + 60_000, [
                "tool_call_id": .string("call-1"), "status": .string("completed"),
                "output": .string("test result: ok. 48 passed; 0 failed; 0 ignored"), "exit_code": .number(0),
            ]),
            Self.event(Self.flakySession, 5, EventKind.toolCall, t0 + 62_000, [
                "tool_call_id": .string("call-2"), "name": .string("shell"), "source": .string("sandbox"),
                "arguments": .object(["command": .string("rg -n wait_state crates/host/tests")]),
            ]),
            Self.event(Self.flakySession, 6, EventKind.toolResult, t0 + 63_000, [
                "tool_call_id": .string("call-2"), "status": .string("completed"),
                "output": .string("common/mod.rs:212: pub async fn wait_state("), "exit_code": .number(0),
            ]),
            Self.event(Self.flakySession, 7, EventKind.toolCall, t0 + 64_000, [
                "tool_call_id": .string("call-3"), "name": .string("fetch"), "source": .string("sandbox"),
                "arguments": .object(["url": .string("https://docs.rs/tokio/latest/tokio/time/fn.timeout.html")]),
            ]),
            Self.event(Self.flakySession, 8, EventKind.toolResult, t0 + 66_000, [
                "tool_call_id": .string("call-3"), "status": .string("completed"), "output": .string("<html>…"),
            ]),
            Self.event(Self.flakySession, 9, EventKind.agentMessage, t0 + 90_000, [
                "text": .string("The test passes locally. The flake comes from a race: `wait_state` polls before the resumed session writes its first event. I made the helper wait for the event instead."),
            ]),
            HostEvent(sessionId: Self.flakySession, seq: 10, type: EventKind.approvalRequested,
                      payload: approvalPayload, ts: t0 + 100_000),
        ] { _ = flaky.ingest(e) }

        var rust = Transcript(sessionId: Self.quickSession)
        for e in [
            Self.event(Self.quickSession, 1, EventKind.prompt, now - 4 * min, [
                "text": .string("What changed in Rust 1.92?"), "device": .string("Nico's iPhone"),
            ]),
            Self.event(Self.quickSession, 2, EventKind.toolCall, now - 4 * min + 2000, [
                "tool_call_id": .string("call-1"), "name": .string("fetch"), "source": .string("sandbox"),
                "arguments": .object(["url": .string("https://blog.rust-lang.org/releases/1.92.0")]),
            ]),
            Self.event(Self.quickSession, 3, EventKind.toolResult, now - 4 * min + 4000, [
                "tool_call_id": .string("call-1"), "status": .string("completed"), "output": .string("<html>…"),
            ]),
            Self.event(Self.quickSession, 4, EventKind.agentMessage, now - 3 * min, [
                "text": .string("""
                    Rust 1.92 stabilises `async` closures in traits, adds lints for never-type fallback, and speeds up incremental builds by about 8%.

                    To update:

                    ```sh
                    rustup update stable
                    cargo +stable build --workspace
                    ```

                    | Change | Area | Before | After | Tracking issue |
                    | --- | --- | ---: | ---: | --- |
                    | Async closures in traits | Language | nightly | stable | rust-lang/rust#62290 |
                    | Never-type fallback lints | Lints | allow | warn | rust-lang/rust#123748 |
                    | Incremental builds | Compiler | 41.2 s | 37.9 s | rust-lang/rust#129776 |
                    """),
            ]),
        ] { _ = rust.ingest(e) }
        if screen == .side {
            let side1 = "side-msrv", side2 = "side-editions"
            for e in [
                Self.event(Self.quickSession, 5, EventKind.sideQuestion, now - 2 * min, [
                    "side_id": .string(side1), "text": .string("Does the relay crate's MSRV allow async closures?"),
                ]),
                Self.event(Self.quickSession, 6, EventKind.sideMessage, now - 2 * min + 4000, [
                    "side_id": .string(side1),
                    "text": .string("Not yet. `crates/relay` declares `rust-version = \"1.85\"`, and async closures need **1.85** for the syntax but **1.92** for use in traits.\n\n- Bump `rust-version` to `1.92`, or\n- keep the boxed futures in `Handler` for now."),
                ]),
                Self.event(Self.quickSession, 7, EventKind.sideEnd, now - 2 * min + 5000, [
                    "side_id": .string(side1), "stop_reason": .string("end_turn"),
                ]),
                Self.event(Self.quickSession, 8, EventKind.sideQuestion, now - min, [
                    "side_id": .string(side2), "text": .string("Which edition are we on?"),
                ]),
                Self.event(Self.quickSession, 9, EventKind.sideMessage, now - min + 3000, [
                    "side_id": .string(side2), "text": .string("All crates use **edition 2024** (set once in the workspace `Cargo.toml`)."),
                ]),
                Self.event(Self.quickSession, 10, EventKind.sideEnd, now - min + 3500, [
                    "side_id": .string(side2), "stop_reason": .string("end_turn"),
                ]),
            ] { _ = rust.ingest(e) }
        }

        var quic = Transcript(sessionId: Self.archivedSession)
        let q0 = now - 4 * 24 * 60 * min
        for e in [
            Self.event(Self.archivedSession, 1, EventKind.prompt, q0, [
                "text": .string("Could the relay use QUIC instead of WebSockets? Sketch it, don't merge anything."),
                "device": .string("Nico's iPhone"),
            ]),
            Self.event(Self.archivedSession, 2, EventKind.agentMessage, q0 + 120_000, [
                "text": .string("It could, but Cloudflare Workers can't accept raw QUIC yet, so the relay would need a separate host. I left the sketch in `spike/quic` and changed nothing else."),
            ]),
            Self.event(Self.archivedSession, 3, EventKind.sessionState, q0 + 200_000, [
                "state": .string(SessionStateName.ended),
            ]),
        ] { _ = quic.ingest(e) }

        var tidy = Transcript(sessionId: Self.plainSession)
        for e in [
            Self.event(Self.plainSession, 1, EventKind.prompt, now - 9 * min, [
                "text": .string("Merge the duplicate meeting notes from last week."), "device": .string("Nico's iPhone"),
            ]),
            Self.event(Self.plainSession, 2, EventKind.agentMessage, now - 8 * min, [
                "text": .string("Merged `2025-11-10 standup.md` into `2025-11-10.md` and removed the duplicate. Nothing else changed."),
            ]),
        ] { _ = tidy.ingest(e) }

        var audit = Transcript(sessionId: Self.subagentSession)
        let a0 = now - 135_000
        let sid = Self.subagentSession
        func call(_ seq: Int64, _ ts: Int64, _ id: String, parent: String, _ name: String,
                  _ args: [String: JSONValue]) -> HostEvent {
            Self.event(sid, seq, EventKind.toolCall, ts, [
                "tool_call_id": .string(id), "name": .string(name), "tool_name": .string(name),
                "source": .string("sandbox"), "parent_tool_call_id": .string(parent), "arguments": .object(args),
            ])
        }
        func result(_ seq: Int64, _ ts: Int64, _ id: String, parent: String, _ out: String) -> HostEvent {
            Self.event(sid, seq, EventKind.toolResult, ts, [
                "tool_call_id": .string(id), "parent_tool_call_id": .string(parent),
                "status": .string("completed"), "output": .string(out),
            ])
        }
        let authPrompt = "Review the relay worker's auth: pairing tokens, device revocation and the WebSocket handshake. Report each issue with the file and line, and how bad it is."
        let perfPrompt = "Measure request latency in relay-worker and find the slowest handler. Report numbers and a suggested fix."
        for e in [
            Self.event(sid, 1, EventKind.prompt, a0, [
                "text": .string("Check the worker for auth bugs and slow paths."), "device": .string("Nico's iPhone"),
            ]),
            Self.event(sid, 2, EventKind.agentMessage, a0 + 4000, [
                "text": .string("I'll split this up: one agent reviews auth, another profiles the hot paths."),
            ]),
            Self.event(sid, 3, EventKind.toolCall, a0 + 5000, [
                "tool_call_id": .string("agent-auth"), "name": .string("Task"), "tool_name": .string("Agent"),
                "source": .string("agent"),
                "arguments": .object(["description": .string("Review auth handling"), "prompt": .string(authPrompt)]),
                "subagent": .object(["description": .string("Review auth handling"),
                                     "agent_type": .string("Explore"), "prompt": .string(authPrompt)]),
            ]),
            Self.event(sid, 4, EventKind.toolCall, now - 38_000, [
                "tool_call_id": .string("agent-perf"), "name": .string("Task"), "tool_name": .string("Agent"),
                "source": .string("agent"),
                "arguments": .object(["description": .string("Profile the hot paths"), "prompt": .string(perfPrompt)]),
                "subagent": .object(["description": .string("Profile the hot paths"),
                                     "agent_type": .string("general-purpose"), "prompt": .string(perfPrompt)]),
            ]),
            call(5, a0 + 9000, "auth-1", parent: "agent-auth", "Read", ["file_path": .string("crates/relay/src/pair.rs")]),
            result(6, a0 + 10_000, "auth-1", parent: "agent-auth", "…"),
            call(7, a0 + 12_000, "auth-2", parent: "agent-auth", "Grep",
                 ["command": .string("rg -n \"token ==\" crates/relay")]),
            result(8, a0 + 13_000, "auth-2", parent: "agent-auth", "src/pair.rs:88: if token == expected {"),
            call(9, a0 + 20_000, "auth-3", parent: "agent-auth", "Read", ["file_path": .string("crates/relay/src/devices.rs")]),
            result(10, a0 + 21_000, "auth-3", parent: "agent-auth", "…"),
            Self.event(sid, 11, EventKind.toolResult, a0 + 77_000, [
                "tool_call_id": .string("agent-auth"), "status": .string("completed"),
                "output": .string("Found **2 issues**: the pairing token is compared with `==`, and revoked devices keep their socket for 30 s.\n\n## Issues\n\n1. **Timing-unsafe token check** — `crates/relay/src/pair.rs:88` compares the pairing token with `==`. Use `subtle::ConstantTimeEq`. *Medium.*\n2. **Revocation lag** — `devices.rs` only re-checks revocation on the 30 s heartbeat, so a revoked device keeps its socket until then. Close its sockets when it's revoked. *High.*\n\nThe WebSocket handshake checks the origin and the token's expiry correctly."),
            ]),
            call(12, now - 34_000, "perf-1", parent: "agent-perf", "Read",
                 ["file_path": .string("src/handlers/tunnel.rs")]),
            result(13, now - 33_000, "perf-1", parent: "agent-perf", "…"),
            call(14, now - 31_000, "perf-2", parent: "agent-perf", "Read",
                 ["file_path": .string("src/handlers/pair.rs")]),
            result(15, now - 30_000, "perf-2", parent: "agent-perf", "…"),
            call(16, now - 28_000, "perf-3", parent: "agent-perf", "Grep",
                 ["command": .string("rg -n \"await\" src/handlers")]),
            result(17, now - 27_000, "perf-3", parent: "agent-perf", "src/handlers/tunnel.rs:41: kv.get(key).await"),
            Self.event(sid, 18, EventKind.subagentMessage, now - 20_000, [
                "parent_tool_call_id": .string("agent-perf"),
                "text": .string("The tunnel handler awaits a KV read on every frame. Benchmarking before and after caching it."),
            ]),
            call(19, now - 12_000, "perf-4", parent: "agent-perf", "Bash",
                 ["command": .string("cargo bench -p relay-worker")]),
        ] { _ = audit.ingest(e) }

        var signup = Transcript(sessionId: Self.filesSession)
        let s0 = now - 6 * min
        let fsid = Self.filesSession
        func attachment(_ id: String, _ name: String, _ mime: String, _ size: Double) -> JSONValue {
            .object(["attachment_id": .string(id), "name": .string(name), "mime": .string(mime), "size": .number(size)])
        }
        for e in [
            Self.event(fsid, 1, EventKind.prompt, s0, [
                "text": .string("Try the new sign-up in your browser and send me a recording."),
                "device": .string("Nico's iPhone"),
            ]),
            Self.event(fsid, 2, EventKind.toolCall, s0 + 3000, [
                "tool_call_id": .string("browse-1"), "name": .string("browser_navigate"), "source": .string("sandbox"),
                "arguments": .object(["url": .string("http://localhost:5173/signup")]),
            ]),
            Self.event(fsid, 3, EventKind.toolResult, s0 + 5000, [
                "tool_call_id": .string("browse-1"), "status": .string("completed"), "output": .string("Opened Sign up"),
            ]),
            Self.event(fsid, 4, EventKind.toolCall, s0 + 6000, [
                "tool_call_id": .string("record-1"), "name": .string("browser_record"), "source": .string("sandbox"),
                "arguments": .object(["seconds": .number(60)]),
            ]),
            Self.event(fsid, 5, EventKind.toolResult, s0 + 52_000, [
                "tool_call_id": .string("record-1"), "status": .string("completed"), "output": .string("Recorded 42 s"),
            ]),
            Self.event(fsid, 6, EventKind.agentMessage, s0 + 60_000, [
                "text": .string("Sign-up works, but Continue stays disabled until the email field loses focus."),
            ]),
            Self.event(fsid, 7, EventKind.agentFile, s0 + 61_000, [
                "attachment": attachment(Self.demoRecording, "signup.mp4", "video/mp4", 3_250_000),
                "kind": .string("recording"),
                "caption": .string("Sign-up, start to finish"),
                "poster": attachment(Self.demoPoster, "signup.jpg", "image/jpeg", 48_000),
                "duration_ms": .number(42_000), "width": .number(1280), "height": .number(800),
                "tool_call_id": .string("send-1"),
            ]),
            Self.event(fsid, 8, EventKind.agentFile, s0 + 62_000, [
                "attachment": attachment(Self.demoScreenshot, "continue-disabled.png", "image/png", 182_000),
                "kind": .string("file"),
                "caption": .string("Continue disabled with a valid email"),
                "width": .number(1280), "height": .number(832),
                "tool_call_id": .string("send-2"),
            ]),
            Self.event(fsid, 9, EventKind.agentFile, s0 + 63_000, [
                "attachment": attachment(Self.demoLog, "signup-test.log", "text/plain", Double(Self.demoLogText.utf8.count)),
                "kind": .string("file"),
                "caption": .string("The full test run"),
                "tool_call_id": .string("send-3"),
            ]),
        ] { _ = signup.ingest(e) }

        transcripts = [Self.subagentSession: audit, Self.flakySession: flaky, Self.quickSession: rust, Self.archivedSession: quic,
                       Self.plainSession: tidy, Self.filesSession: signup]
        usageQuotas = Self.demoUsageQuotas(now: now)
    }

    private static func demoUsageQuotas(now: Int64) -> UsageQuotasReportModel {
        let hour: Int64 = 3_600_000
        let day: Int64 = 24 * hour
        return UsageQuotasReportModel(
            providers: [
                ProviderQuotaModel(
                    id: "claude-work",
                    agent: "claude",
                    displayName: "Claude Code",
                    profileId: "claude-work",
                    profileName: "Work",
                    plan: "Max 5x",
                    source: .live,
                    windows: [
                        QuotaWindowModel(id: "five_hour", label: "5-hour", windowMinutes: 300, usedPct: 37, resetsAt: now + 2 * hour + 18 * 60_000),
                        QuotaWindowModel(id: "seven_day", label: "Weekly", windowMinutes: 10_080, usedPct: 62, resetsAt: now + 3 * day + 6 * hour),
                        QuotaWindowModel(id: "seven_day_sonnet", label: "Weekly", group: "Sonnet", windowMinutes: 10_080, usedPct: 14, resetsAt: now + 3 * day + 6 * hour),
                    ],
                    credits: QuotaCreditsModel(enabled: true, usedUsd: 8.40, limitUsd: 50.0, remainingUsd: 41.60, usedPct: 16.8),
                    local: LocalQuotaActivityModel(dailyTokens: 184_000, weeklyTokens: 1_920_000, dailyCostUsd: 2.35, weeklyCostUsd: 21.40, billing: .subEquiv),
                    fetchedAt: now - 90_000
                ),
                ProviderQuotaModel(
                    id: "codex",
                    agent: "codex",
                    displayName: "Codex",
                    plan: "Pro",
                    source: .live,
                    windows: [
                        QuotaWindowModel(id: "primary", label: "5-hour", windowMinutes: 300, usedPct: 81, resetsAt: now + hour + 42 * 60_000),
                        QuotaWindowModel(id: "secondary", label: "Weekly", windowMinutes: 10_080, usedPct: 44, resetsAt: now + 4 * day + 11 * hour),
                    ],
                    local: LocalQuotaActivityModel(dailyTokens: 92_000, weeklyTokens: 860_000, dailyCostUsd: 1.10, weeklyCostUsd: 9.80, billing: .subEquiv),
                    fetchedAt: now - 90_000
                ),
                ProviderQuotaModel(
                    id: "antigravity",
                    agent: "antigravity",
                    displayName: "Antigravity CLI",
                    plan: "Google AI Pro",
                    source: .live,
                    windows: [
                        QuotaWindowModel(id: "gemini:5h", label: "5-hour", group: "Gemini", windowMinutes: 300, usedPct: 24, resetsAt: now + 3 * hour + 5 * 60_000),
                        QuotaWindowModel(id: "gemini:7d", label: "Weekly", group: "Gemini", windowMinutes: 10_080, usedPct: 51, resetsAt: now + 5 * day),
                        QuotaWindowModel(id: "claude-gpt:5h", label: "5-hour", group: "Claude & GPT", windowMinutes: 300, usedPct: 0, resetsAt: nil),
                    ],
                    local: LocalQuotaActivityModel(dailyTokens: 64_000, weeklyTokens: 410_000, dailyCostUsd: 0.45, weeklyCostUsd: 3.10, billing: .subEquiv),
                    fetchedAt: now - 90_000
                ),
                ProviderQuotaModel(
                    id: "opencode",
                    agent: "opencode",
                    displayName: "OpenCode",
                    plan: "API",
                    source: .localUsage,
                    local: LocalQuotaActivityModel(dailyTokens: 48_500, weeklyTokens: 520_000, dailyCostUsd: 0.32, weeklyCostUsd: 3.45, billing: .apiExact),
                    fetchedAt: now - 90_000
                ),
            ],
            fetchedAt: now - 90_000,
            cached: false
        )
    }

    /// Ideas kept for later in relay and notes: one became a session (the
    /// flaky test, still open), one is done.
    private static func demoNotes(now: Int64) -> [NoteModel] {
        let hour: Int64 = 3_600_000
        func note(_ id: String, _ ws: String, _ text: String, ago: Int64, doneAgo: Int64? = nil, sessions: [String] = []) -> NoteModel {
            NoteModel(noteId: id, workspaceId: ws, text: text, doneAt: doneAgo.map { now - $0 * hour },
                      sessionIds: sessions.isEmpty ? nil : sessions, createdAt: now - ago * hour, updatedAt: now - ago * hour)
        }
        return NoteModel.sorted([
            note(rateLimitNote, "ws-relay", "Rate-limit pairing attempts\nA phone that keeps failing the handshake should back off, not hammer the relay.\nMaybe 5 tries a minute per device key, then a cool-down the desktop can clear.", ago: 2, sessions: [flakySession]),
            note("note-oauth", "ws-relay", "Refresh OAuth tokens before they expire\nNot only on a 401: check expires_at when a session starts.", ago: 26),
            note("note-reading", "ws-notes", "Sort the reading list by topic\nRust, relays, design.", ago: 50),
            note("note-quic", "ws-relay", "Try QUIC for the tunnel", ago: 120, doneAgo: 72, sessions: [archivedSession]),
        ])
    }

    /// Three automations: a weekly schedule, a Sentry webhook (running) and
    /// a weekday schedule that is off.
    private static func demoAutomations(now: Int64) -> [AutomationModel] {
        let min: Int64 = 60_000, day: Int64 = 24 * 60 * min
        let monday = Self.next(weekday: 2, hour: 9)
        let sentryRun = AutomationRunModel(
            runId: "run-sentry-2", automationId: sentryAutomation, sessionId: quickSession,
            trigger: RunTriggerName.webhook, scheduledFor: nil, startedAt: now - 4 * min, finishedAt: nil,
            outcome: RunOutcomeName.running, summary: nil,
            detail: "TypeError: Cannot read properties of undefined (reading 'id')")
        return [
            AutomationModel(
                automationId: upgradeAutomation, name: "Upgrade dependencies", enabled: true,
                workspaceId: "ws-relay", agent: "claude", profileId: "claude-work",
                prompt: AutomationExamples.schedule[0].prompt, trigger: .schedule(cron: "0 9 * * 1"),
                autoApprove: [AutomationTool.createPullRequest, AutomationTool.gitPush], maxMinutes: 60,
                createdAt: now - 30 * day, updatedAt: now - 30 * day, scheduleText: "Every Monday at 09:00",
                nextRunAt: monday, lastRun: automationRuns[upgradeAutomation]?.first, webhook: nil),
            AutomationModel(
                automationId: sentryAutomation, name: "Investigate Sentry alerts", enabled: true,
                workspaceId: "ws-relay", agent: "claude", profileId: "claude-work",
                prompt: "A Sentry alert fired: {{sentry.title}}\nRule: {{sentry.rule}}\nIn Sentry: {{sentry.url}}\n\nInvestigate it with the Sentry connector: read the issue, its latest events, stack trace and breadcrumbs, then find the cause in this repository. Write up what you found: the cause, how sure you are, and the fix. If the fix is small and clear, make it on this branch with a test, commit it, push the branch and open a pull request.",
                trigger: .webhook(WebhookTriggerModel(source: "sentry", dedupeKey: "{{sentry.issue_id}}")),
                autoApprove: [AutomationTool.createPullRequest], maxMinutes: 45,
                createdAt: now - 12 * day, updatedAt: now - 12 * day, scheduleText: nil, nextRunAt: nil,
                lastRun: sentryRun,
                webhook: WebhookInfoModel(
                    url: "https://agenthost-relay.example.net/hook/h_4f9c2e7b1d0a6385",
                    hasSecret: true,
                    lastDelivery: WebhookDeliveryModel(at: now - 4 * min, result: "started",
                                                       detail: "TypeError: Cannot read properties of undefined (reading 'id')"))),
            AutomationModel(
                automationId: maintenanceAutomation, name: "Routine maintenance", enabled: false,
                workspaceId: "ws-notes", agent: "codex", profileId: nil,
                prompt: AutomationExamples.schedule[1].prompt, trigger: .schedule(cron: "30 7 * * 1-5"),
                autoApprove: nil, maxMinutes: 30,
                createdAt: now - 20 * day, updatedAt: now - 3 * day, scheduleText: "Weekdays at 07:30",
                nextRunAt: nil,
                lastRun: AutomationRunModel(
                    runId: "run-maint-1", automationId: maintenanceAutomation, sessionId: "demo-import",
                    trigger: RunTriggerName.schedule, scheduledFor: now - 3 * day, startedAt: now - 3 * day,
                    finishedAt: now - 3 * day + 6 * min, outcome: RunOutcomeName.failed, summary: nil,
                    detail: "The agent exited (code 1)"),
                webhook: nil),
        ]
    }

    /// The next `weekday` (1 = Sunday) at `hour`:00, in milliseconds.
    private static func next(weekday: Int, hour: Int) -> Int64 {
        let date = Calendar.current.nextDate(
            after: Date(), matching: DateComponents(hour: hour, minute: 0, weekday: weekday),
            matchingPolicy: .nextTime) ?? Date().addingTimeInterval(86_400)
        return Int64(date.timeIntervalSince1970 * 1000)
    }

    /// `automation.runs` answers, newest first.
    static let automationRuns: [String: [AutomationRunModel]] = {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let min: Int64 = 60_000, day: Int64 = 24 * 60 * min
        let lastMonday = now - 4 * day - 9 * 60 * min
        func run(_ id: String, _ auto: String, _ session: String?, _ trigger: String, _ start: Int64,
                 _ minutes: Int64, _ outcome: String, summary: String? = nil, detail: String? = nil) -> AutomationRunModel {
            AutomationRunModel(runId: id, automationId: auto, sessionId: session, trigger: trigger,
                               scheduledFor: trigger == RunTriggerName.manual ? nil : start, startedAt: start,
                               finishedAt: start + minutes * min, outcome: outcome, summary: summary, detail: detail)
        }
        return [
            DemoData.upgradeAutomation: [
                run("run-up-3", DemoData.upgradeAutomation, DemoData.upgradeSession, RunTriggerName.schedule, lastMonday, 14,
                    RunOutcomeName.succeeded, summary: "Upgraded 12 crates (tokio 1.48, axum 0.8); all tests pass. Opened pull request #482."),
                run("run-up-2", DemoData.upgradeAutomation, "demo-weekly", RunTriggerName.catchUp, lastMonday - 7 * day + 2 * min, 60,
                    RunOutcomeName.timedOut, detail: "Stopped after 60 minutes."),
                run("run-up-1", DemoData.upgradeAutomation, nil, RunTriggerName.schedule, lastMonday - 14 * day, 0,
                    RunOutcomeName.skipped, detail: "The previous run was still going."),
            ],
            DemoData.sentryAutomation: [
                run("run-sentry-1", DemoData.sentryAutomation, DemoData.flakySession, RunTriggerName.webhook, now - 2 * day, 9,
                    RunOutcomeName.succeeded, summary: "A null session id after a reconnect; fixed in relay-worker with a test. Opened pull request #479.",
                    detail: "TypeError: session is undefined"),
            ],
            DemoData.maintenanceAutomation: [],
        ]
    }()

    /// The demo's answer to any side question asked.
    static let sideAnswer = "Short answer: yes. The session keeps going; this answer comes from a fork of the conversation, so nothing you ask here changes what the agent is doing."

    /// A screenshot-like image, as if pasted from the clipboard.
    static func pastedImage() -> UIImage {
        let size = CGSize(width: 390, height: 300)
        return UIGraphicsImageRenderer(size: size).image { ctx in
            UIColor(red: 0.12, green: 0.14, blue: 0.2, alpha: 1).setFill()
            ctx.fill(CGRect(origin: .zero, size: size))
            UIColor.systemBlue.setFill()
            ctx.fill(CGRect(x: 24, y: 40, width: 420, height: 60))
            UIColor.systemOrange.setFill()
            ctx.fill(CGRect(x: 24, y: 120, width: 200, height: 140))
        }
    }

    // MARK: Files from the agent

    static let demoRecording = "att-signup-mp4"
    static let demoPoster = "att-signup-poster"
    static let demoScreenshot = "att-signup-png"
    static let demoLog = "att-signup-log"

    /// Tapping the recording: the demo ships no video.
    static let noRecordingMessage = "The demo has no video to play. Connected to your computer, the recording downloads and plays here."

    static let demoLogText = """
    signup.spec.ts
      ✓ shows the sign-up form (412 ms)
      ✓ rejects a malformed email (230 ms)
      ✗ enables Continue once the email is valid (5004 ms)
          Timed out waiting for button "Continue" to be enabled.
          The button is enabled only after the email field's blur event.
      ✓ creates the account after blur (1890 ms)

    3 passed, 1 failed (7.5 s)
    """

    /// A downloaded file's bytes (the log); nil for the recording.
    static func agentFileData(_ attachmentId: String) -> Data? {
        attachmentId == demoLog ? Data(demoLogText.utf8) : nil
    }

    /// The recording's poster or the screenshot: a sign-up form, as a
    /// browser would show it.
    static func agentImage(_ attachmentId: String) -> UIImage {
        let poster = attachmentId == demoPoster
        let size = poster ? CGSize(width: 640, height: 400) : CGSize(width: 640, height: 416)
        return UIGraphicsImageRenderer(size: size).image { ctx in
            UIColor(white: 0.95, alpha: 1).setFill()
            ctx.fill(CGRect(origin: .zero, size: size))
            func rounded(_ r: CGRect, _ color: UIColor, stroke: UIColor? = nil) {
                let path = UIBezierPath(roundedRect: r, cornerRadius: 10)
                color.setFill()
                path.fill()
                if let stroke {
                    stroke.setStroke()
                    path.lineWidth = 2
                    path.stroke()
                }
            }
            if poster {
                UIColor(white: 0.82, alpha: 1).setFill()
                ctx.fill(CGRect(x: 0, y: 0, width: size.width, height: 44))
                rounded(CGRect(x: 160, y: 84, width: 320, height: 28), UIColor(white: 0.56, alpha: 1))
                rounded(CGRect(x: 160, y: 140, width: 320, height: 52), .white, stroke: UIColor(white: 0.78, alpha: 1))
                rounded(CGRect(x: 160, y: 208, width: 320, height: 52), .white, stroke: UIColor(white: 0.78, alpha: 1))
                rounded(CGRect(x: 160, y: 288, width: 320, height: 56), UIColor.systemBlue.withAlphaComponent(0.35))
            } else {
                rounded(CGRect(x: 72, y: 72, width: 496, height: 64), .white, stroke: .systemRed)
                rounded(CGRect(x: 72, y: 156, width: 300, height: 22), UIColor.systemRed.withAlphaComponent(0.6))
                rounded(CGRect(x: 72, y: 260, width: 496, height: 72), UIColor(white: 0.78, alpha: 1))
            }
        }
    }

    /// GitHub's mark stand-in, as a PNG data URL (like the host sends).
    private static func demoIcon() -> String? {
        let size = CGSize(width: 64, height: 64)
        let image = UIGraphicsImageRenderer(size: size).image { _ in
            UIColor.black.setFill()
            UIBezierPath(ovalIn: CGRect(origin: .zero, size: size)).fill()
            let config = UIImage.SymbolConfiguration(pointSize: 30, weight: .bold)
            if let glyph = UIImage(systemName: "chevron.left.forwardslash.chevron.right", withConfiguration: config)?
                .withTintColor(.white, renderingMode: .alwaysOriginal) {
                let g = glyph.size
                glyph.draw(in: CGRect(x: (size.width - g.width) / 2, y: (size.height - g.height) / 2,
                                      width: g.width, height: g.height))
            }
        }
        return image.pngData().map { "data:image/png;base64,\($0.base64EncodedString())" }
    }

    /// The text shown while dictating on the `dictating` screen.
    static let dictationText = "Which of those matter for the relay crate and do we need to bump the"

    /// `project.browse` answers for the folder picker.
    static func browse(_ path: String?) -> ProjectBrowseInfo {
        let root = "/home/nico/Code"
        guard let path else {
            return ProjectBrowseInfo(roots: [root], path: nil, parent: nil,
                                     folders: [ProjectFolderInfo(name: "Code", path: root, workspaceId: nil)])
        }
        guard path == root else {
            return ProjectBrowseInfo(roots: [root], path: path, parent: root, folders: [])
        }
        let names = ["agenthost-site", "blog", "dotfiles", "relay", "scratch-ideas"]
        return ProjectBrowseInfo(roots: [root], path: root, parent: nil, folders: names.map {
            ProjectFolderInfo(name: $0, path: "\(root)/\($0)", workspaceId: $0 == "relay" ? "ws-relay" : nil)
        })
    }

    private static func agent(_ agent: String, _ name: String, profile: (String, String)? = nil,
                              dir: String? = nil, loggedIn: Bool = true) -> AgentStatusInfo {
        AgentStatusInfo(
            agent: agent, displayName: name, installed: true, version: "1.0.0", loggedIn: loggedIn,
            available: loggedIn, problem: loggedIn ? nil : "Not logged in on the computer",
            fix: loggedIn ? nil : "\(agent) login", profileId: profile?.0 ?? agent,
            profileName: profile?.1, configDir: dir)
    }

    private static func event(_ sid: String, _ seq: Int64, _ type: String, _ ts: Int64,
                              _ payload: [String: JSONValue]) -> HostEvent {
        HostEvent(sessionId: sid, seq: seq, type: type, payload: .object(payload), ts: ts)
    }
}
#endif
