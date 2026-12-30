import SwiftUI

enum Route: Hashable {
    case session(String)
    case settings
    case archived
    /// Settings → Notifications (protocol 4 hosts).
    case notifications
    /// Settings → Automations, and one automation (protocol 5 hosts).
    case automations
    case automation(String)
    /// Notes, and one note (protocol 9 hosts).
    case notes
    case note(String)
    /// A workspace's memory notebook (protocol 27 hosts).
    case memory(String)
    /// Mobile Usage Limits screen (protocol 32 hosts).
    case usageLimits
}

/// Sessions grouped by workspace (Quick tasks first). The host's name and
/// status sit at the top left of the navigation bar, level with Screen and
/// Settings at the top right; Search and New in glass at the bottom. Each
/// workspace's name is the first row of its card; tapping it collapses the
/// workspace into that row, or expands it again.
struct SessionsView: View {
    @EnvironmentObject private var model: AppModel
    @State private var path: [Route] = []
    @State private var showNew = false
    @State private var showScreen = false
    @State private var approvalShown: PendingApprovalModel?
    @State private var showApprovalList = false
    @State private var search = ""
    /// Asking before archiving a live session.
    @State private var archiving: SessionInfo?
    /// Pending fork triggered from a session's context menu.
    @State private var forkRequest: ForkRequest?
    /// The New Note sheet, from a workspace's menu.
    @State private var newNoteIn: NewNoteTarget?
    /// Workspaces collapsed on this phone: their ids, one per line.
    @AppStorage("collapsedWorkspaces") private var collapsedIds = ""

    private var collapsed: Set<String> {
        Set(collapsedIds.split(separator: "\n").map(String.init))
    }

    private func toggleCollapsed(_ workspaceId: String) {
        var ids = collapsed
        if ids.remove(workspaceId) == nil { ids.insert(workspaceId) }
        collapsedIds = ids.sorted().joined(separator: "\n")
    }

    private var groups: [SessionGroup] {
        let q = search.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return model.groupedSessions }
        return model.groupedSessions.compactMap { g in
            let hits = g.sessions.filter { s in
                (s.title ?? "").localizedCaseInsensitiveContains(q)
                    || model.agentLabel(s).localizedCaseInsensitiveContains(q)
                    || g.workspaceName.localizedCaseInsensitiveContains(q)
            }
            return hits.isEmpty ? nil : SessionGroup(workspaceId: g.workspaceId, workspaceName: g.workspaceName, sessions: hits)
        }
    }

    var body: some View {
        NavigationStack(path: $path) {
            List {
                if model.showsConnectionStatus {
                    Section {
                        ConnectionStatusRow()
                    }
                }
                if model.anyWaitingApproval && search.isEmpty {
                    Section {
                        ApprovalBanner { first in openApprovals(first) }
                            .listRowBackground(
                                RoundedRectangle(cornerRadius: 24, style: .continuous)
                                    .fill(Palette.orange.opacity(0.16))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 24, style: .continuous)
                                            .strokeBorder(Palette.orange.opacity(0.35), lineWidth: 0.5)
                                    )
                            )
                    }
                }
                if let firstDecision = model.pendingDecisions.first, search.isEmpty {
                    Section {
                        DecisionBanner(decisions: model.pendingDecisions) {
                            path.append(.session(firstDecision.sessionId))
                        }
                        .listRowBackground(
                            RoundedRectangle(cornerRadius: 24, style: .continuous)
                                .fill(Color.accentColor.opacity(0.16))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 24, style: .continuous)
                                        .strokeBorder(Color.accentColor.opacity(0.35), lineWidth: 0.5)
                                )
                        )
                    }
                }

                ForEach(groups) { group in
                    // Searching shows every match, collapsed or not.
                    let isCollapsed = search.isEmpty && collapsed.contains(group.workspaceId)
                    Section {
                        WorkspaceRow(
                            title: model.isQuickTasks(group.workspaceId) ? "Quick tasks" : group.workspaceName,
                            sessions: group.sessions,
                            collapsed: isCollapsed,
                            toggle: search.isEmpty ? { toggleCollapsed(group.workspaceId) } : nil
                        )
                        .listRowSeparator(.hidden)
                        .contextMenu {
                            if model.hostSupportsNotes {
                                Button {
                                    newNoteIn = NewNoteTarget(workspaceId: group.workspaceId)
                                } label: {
                                    Label("New Note", systemImage: "square.and.pencil")
                                }
                            }
                            if model.hostSupportsMemory {
                                Button {
                                    path.append(.memory(group.workspaceId))
                                } label: {
                                    Label("Memory", systemImage: "brain")
                                }
                            }
                        }
                        if !isCollapsed {
                            ForEach(group.sessions) { s in
                                NavigationLink(value: Route.session(s.sessionId)) {
                                    SessionRow(session: s)
                                }
                                .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                    Button {
                                        archiving = s
                                    } label: {
                                        Label("Archive", systemImage: "archivebox")
                                    }
                                    .tint(.indigo)
                                }
                                .contextMenu {
                                    if model.canFork(s) {
                                        Button {
                                            forkRequest = ForkRequest(sessionId: s.sessionId)
                                        } label: {
                                            Label("Fork Session", systemImage: "arrow.triangle.branch")
                                        }
                                    }
                                    Button {
                                        archiving = s
                                    } label: {
                                        Label("Archive", systemImage: "archivebox")
                                    }
                                }
                            }
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .animation(.default, value: model.showsConnectionStatus)
            .animation(.bouncy, value: collapsedIds)
            // An archived row fades out of the list straight away.
            .animation(.default, value: model.archiving)
            .sensoryFeedback(.selection, trigger: collapsedIds)
            .environment(\.defaultMinListRowHeight, 20)
            .contentMargins(.top, 14, for: .scrollContent)
            .overlay {
                if model.groupedSessions.isEmpty {
                    ContentUnavailableView {
                        Label("No Sessions", systemImage: "rectangle.stack")
                    } description: {
                        Text("Start one with the + button.")
                    }
                } else if groups.isEmpty {
                    ContentUnavailableView.search(text: search)
                }
            }
            .refreshable {
                if model.link.isOnline {
                    await model.refreshAll()
                } else {
                    model.retryNow()
                }
            }
            // The title stays for the back button in pushed screens; the
            // bar shows HostTitleItem instead.
            .navigationTitle(model.hostName)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                HostTitleItem()
                if model.hostSupportsUsageQuotas {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            path.append(.usageLimits)
                        } label: {
                            ZStack(alignment: .topTrailing) {
                                ToolbarIcon(systemName: "gauge.with.dots.needle.33percent")
                                if let peak = model.highestQuotaPressure, peak >= 80 {
                                    Circle()
                                        .fill(peak >= 88 ? Palette.red : Palette.orange)
                                        .frame(width: 8, height: 8)
                                        .offset(x: 2, y: -2)
                                }
                            }
                        }
                        .accessibilityLabel("Usage Limits")
                    }
                }
                if model.hostSupportsNotes {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            path.append(.notes)
                        } label: {
                            ToolbarIcon(systemName: "note.text")
                        }
                        .accessibilityLabel("Notes")
                    }
                }
                // The bar has room for three buttons beside the host name;
                // a fourth makes iOS fold the last ones into its own "…"
                // button, which cannot show icon-only buttons and does
                // nothing when tapped. So the rest live in this menu.
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        if model.screenStatus?.policy.enabled == true {
                            Button {
                                showScreen = true
                            } label: {
                                Label("Host Screen", systemImage: "display")
                            }
                            .disabled(!model.link.isOnline)
                        }
                        Button {
                            path.append(.settings)
                        } label: {
                            Label("Settings", systemImage: "gearshape")
                        }
                    } label: {
                        ToolbarIcon(systemName: "ellipsis")
                    }
                    .accessibilityLabel("More")
                }
            }
            .modifier(SessionsBottomBar(search: $search, canCompose: model.link.isOnline) { showNew = true })
            .navigationDestination(for: Route.self) { route in
                switch route {
                case let .session(id):
                    SessionView(sessionId: id)
                case .settings:
                    SettingsView()
                case .archived:
                    ArchivedSessionsView()
                case .notifications:
                    NotificationsSettingsView()
                case .automations:
                    AutomationsView()
                case let .automation(id):
                    AutomationDetailView(automationId: id)
                case .notes:
                    NotesView()
                case let .note(id):
                    NoteView(noteId: id)
                case let .memory(workspaceId):
                    MemoryView(workspaceId: workspaceId)
                case .usageLimits:
                    UsageLimitsView()
                }
            }
            .archiveFlow($archiving)
            .forkFlow($forkRequest) { forked in
                path.append(.session(forked.sessionId))
            }
            .sheet(item: $newNoteIn) { target in
                NewNoteView(workspaceId: target.workspaceId)
                    .environmentObject(model)
                    // Saved from here: the list is loaded so it shows.
                    .task { if model.notes == nil { await model.refreshNotes() } }
            }
            .sheet(isPresented: $showNew) {
                NewSessionView { created in
                    showNew = false
                    path.append(.session(created.sessionId))
                }
                .environmentObject(model)
            }
            .sheet(item: $approvalShown) { a in
                ApprovalView(approvalId: a.approvalId, initial: a)
                    .environmentObject(model)
            }
            .sheet(isPresented: $showApprovalList) {
                ApprovalListView()
                    .environmentObject(model)
            }
            .fullScreenCover(isPresented: $showScreen) {
                HostScreenView(startImmediately: demoStreams)
                    .environmentObject(model)
            }
        }
        .onAppear { openRequestedSession() }
        .onChange(of: model.openSessionRequest) { _, _ in openRequestedSession() }
        #if DEBUG
        .task { openDemoScreen() }
        #endif
    }

    /// A tapped notification: show its session, over whatever was open.
    private func openRequestedSession() {
        guard let sid = model.openSessionRequest else { return }
        model.openSessionRequest = nil
        showNew = false
        showScreen = false
        showApprovalList = false
        approvalShown = nil
        path = [.session(sid)]
    }

    /// Demo screenshots: the screen viewer starts streaming at once.
    private var demoStreams: Bool {
        #if DEBUG
        DemoData.requestedScreen == .screen
        #else
        false
        #endif
    }

    private func openApprovals(_ first: PendingApprovalModel?) {
        if model.approvals.count == 1, let a = first {
            approvalShown = a
        } else {
            showApprovalList = true
            Task { await model.refreshApprovals() }
        }
    }

    #if DEBUG
    private func openDemoScreen() {
        guard model.isDemo, path.isEmpty, let screen = DemoData.requestedScreen else { return }
        switch screen {
        case .session: path = [.session(DemoData.flakySession)]
        case .dictating: path = [.session(DemoData.quickSession)]
        case .settings: path = [.settings]
        case .new, .newLogin, .picker: showNew = true
        case .archived: path = [.settings, .archived]
        case .archivedSession: path = [.settings, .archived, .session(DemoData.archivedSession)]
        case .side, .config, .paste, .quick, .btw, .slash: path = [.session(DemoData.quickSession)]
        case .plain: path = [.session(DemoData.plainSession)]
        case .subagents: path = [.session(DemoData.subagentSession)]
        case .files: path = [.session(DemoData.filesSession)]
        case .screen, .screenPicker: showScreen = true
        case .notifications, .notificationsOwnKey: path = [.settings, .notifications]
        case .automations, .automationNew: path = [.settings, .automations]
        case .automation: path = [.settings, .automations, .automation(DemoData.upgradeAutomation)]
        case .automationWebhook: path = [.settings, .automations, .automation(DemoData.sentryAutomation)]
        case .notes, .noteNew: path = [.notes]
        case .note: path = [.notes, .note(DemoData.rateLimitNote)]
        case .limits: path = [.usageLimits]
        case .sessions, .pair, .pairNotifications, .pairAPNsKey: break
        }
    }
    #endif
}

/// Search and New at the bottom: the system search field in the bottom
/// glass toolbar on iOS 26; a material capsule and a tinted circle before.
private struct SessionsBottomBar: ViewModifier {
    @Binding var search: String
    var canCompose: Bool
    var compose: () -> Void

    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content
                .searchable(text: $search, prompt: "Search")
                .toolbar {
                    DefaultToolbarItem(kind: .search, placement: .bottomBar)
                    ToolbarSpacer(.fixed, placement: .bottomBar)
                    ToolbarItem(placement: .bottomBar) {
                        Button(action: compose) {
                            NewSessionIcon()
                        }
                        .buttonStyle(.glassProminent)
                        .disabled(!canCompose)
                        .accessibilityLabel("New session")
                    }
                }
        } else {
            content
                .safeAreaInset(edge: .bottom) {
                    HStack(spacing: 10) {
                        HStack(spacing: 8) {
                            Image(systemName: "magnifyingglass")
                                .foregroundStyle(.secondary)
                            TextField("Search", text: $search)
                                .submitLabel(.search)
                            if !search.isEmpty {
                                Button {
                                    search = ""
                                } label: {
                                    Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                                }
                                .accessibilityLabel("Clear search")
                            }
                        }
                        .padding(.horizontal, 16)
                        .frame(height: 48)
                        .glassSurface(Capsule())
                        Button(action: compose) {
                            NewSessionIcon()
                                .foregroundStyle(.white)
                        }
                        .buttonStyle(GlassCircleButtonStyle(size: 48, tint: .accentColor))
                        .disabled(!canCompose)
                        .accessibilityLabel("New session")
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 4)
                }
        }
    }
}

/// The New session button's glyph: a bold plus, large enough to fill the
/// button.
private struct NewSessionIcon: View {
    var body: some View {
        Image(systemName: "plus")
            .font(.title2.weight(.semibold))
            .imageScale(.large)
    }
}

/// The host's name over "● Connected · 4 sessions", at the top left of the
/// sessions list's navigation bar, without the glass capsule iOS 26 would
/// put behind it. The inline title is hidden by an empty principal item.
struct HostTitleItem: ToolbarContent {
    var body: some ToolbarContent {
        if #available(iOS 26, *) {
            title.sharedBackgroundVisibility(.hidden)
            blank.sharedBackgroundVisibility(.hidden)
        } else {
            title
            blank
        }
    }

    private var title: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            HostTitle()
        }
    }

    private var blank: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            Color.clear
                .frame(width: 1, height: 1)
                .accessibilityHidden(true)
        }
    }
}

private struct HostTitle: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        // The bar sizes a leading item by its compressed width, which for
        // one-line text is a letter and "…"; IdealWidth asks for the full
        // width instead, capped so a long name can't reach the buttons.
        IdealWidth(max: 220) {
            VStack(alignment: .leading, spacing: 0) {
                Text(model.hostName)
                    .font(.title2.weight(.bold))
                    .lineLimit(1)
                    .truncationMode(.tail)
                HostStatusLine()
            }
        }
        .padding(.leading, 4)
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// Sizes its content at its ideal width, up to `max`, whatever width it is
/// offered (truncating beyond `max`). Like `fixedSize()`, but capped.
private struct IdealWidth: Layout {
    let max: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let content = subviews.first else { return .zero }
        let width = min(content.sizeThatFits(.unspecified).width, max)
        return content.sizeThatFits(ProposedViewSize(width: width, height: nil))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(
            at: bounds.origin,
            anchor: .topLeading,
            proposal: ProposedViewSize(width: bounds.width, height: bounds.height)
        )
    }
}

/// "● Connected · 4 sessions" under the host's name.
struct HostStatusLine: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let line = Line(model: model)
        HStack(spacing: 5) {
            Circle().fill(line.color).frame(width: 7, height: 7)
            Text(line.text)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .accessibilityElement(children: .combine)
    }

    @MainActor
    struct Line {
        let model: AppModel

    var color: Color {
        switch model.link {
        case .online: return Palette.green
        case .connecting: return .blue
        case .updateRequired: return Palette.red
        default: return Palette.orange
        }
    }

    var text: String {
        let live = model.sessions.filter { !SessionStateName.isTerminal($0.state) }.count
        switch model.link {
        case .online:
            return "Connected · \(live) \(live == 1 ? "session" : "sessions")"
        default:
            if let at = model.cachedAt {
                return "\(model.link.label) · cached \(at.formatted(.relative(presentation: .named)))"
            }
            return model.link.label
        }
    }
    }
}

/// A grouped-list section header in the classic style: small capitals.
struct GroupHeader: View {
    let title: String
    init(_ title: String) { self.title = title }

    var body: some View {
        Text(title)
            .font(.footnote)
            .textCase(.uppercase)
            .foregroundStyle(.secondary)
    }
}

/// A workspace's name as the first row of its card. Expanded: small
/// capitals above the sessions, a chevron pointing down. Collapsed: the
/// sessions fold away and the name grows into a headline with a jump, over
/// the session count and the most urgent status; the chevron turns to point
/// right like the session rows. `toggle` is nil while searching: then there
/// is no chevron and nothing to tap.
struct WorkspaceRow: View {
    let title: String
    let sessions: [SessionInfo]
    let collapsed: Bool
    var toggle: (() -> Void)?

    /// How far the name rises and how much it grows mid-jump.
    private struct Jump {
        var lift = 0.0
        var scale = 1.0
    }

    var body: some View {
        if let toggle {
            Button(action: toggle) { content }
                .buttonStyle(.plain)
                .accessibilityValue(collapsed ? "Collapsed, \(summary)" : "Expanded")
                .accessibilityHint(collapsed ? "Shows this project's sessions" : "Hides this project's sessions")
        } else {
            content
        }
    }

    private var content: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(collapsed ? .headline : .footnote)
                    .textCase(collapsed ? nil : .uppercase)
                    .foregroundStyle(collapsed ? Color.primary : Color.secondary)
                    .lineLimit(1)
                    .keyframeAnimator(initialValue: Jump(), trigger: collapsed) { name, jump in
                        name
                            .scaleEffect(jump.scale, anchor: .leading)
                            .offset(y: -jump.lift)
                    } keyframes: { _ in
                        KeyframeTrack(\.lift) {
                            SpringKeyframe(6, duration: 0.14, spring: .snappy)
                            SpringKeyframe(0, duration: 0.5, spring: .bouncy(extraBounce: 0.15))
                        }
                        KeyframeTrack(\.scale) {
                            SpringKeyframe(1.06, duration: 0.14, spring: .snappy)
                            SpringKeyframe(1, duration: 0.5, spring: .bouncy(extraBounce: 0.15))
                        }
                    }
                if collapsed {
                    HStack(spacing: 5) {
                        SessionStatusMark(status: urgent)
                        Text(summary)
                            .font(.footnote)
                            .foregroundStyle(urgent == .needsYou || urgent == .failed ? urgent.color : .secondary)
                            .lineLimit(1)
                    }
                    .transition(.opacity.combined(with: .move(edge: .top)))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if toggle != nil {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .rotationEffect(.degrees(collapsed ? 0 : 90))
            }
        }
        .padding(.vertical, collapsed ? 2 : -4)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityAddTraits(.isHeader)
    }

    /// The status that most needs attention among the workspace's sessions.
    private var urgent: SessionStatus {
        let all = sessions.map { SessionStatus(state: $0.state) }
        let order: [SessionStatus] = [.needsYou, .failed, .working, .yourTurn]
        return order.first { all.contains($0) } ?? .ended
    }

    /// "3 sessions · Needs approval"
    private var summary: String {
        let n = sessions.count
        return "\(n) \(n == 1 ? "session" : "sessions") · \(urgent.label)"
    }
}

extension Section where Parent == GroupHeader, Footer == EmptyView, Content: View {
    /// A section with a small-capitals header.
    init(caps title: String, @ViewBuilder content: () -> Content) {
        self.init(content: content, header: { GroupHeader(title) })
    }
}

/// The prominent "N approvals waiting" row at the top of the list.
struct ApprovalBanner: View {
    @EnvironmentObject private var model: AppModel
    var onTap: (PendingApprovalModel?) -> Void

    var body: some View {
        Button {
            onTap(model.approvals.first)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "bell.fill")
                    .font(.system(size: 15))
                    .foregroundStyle(.black)
                    .frame(width: 34, height: 34)
                    .background(Palette.orange, in: Circle())
                VStack(alignment: .leading, spacing: 1) {
                    Text(title)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(.primary)
                    Group {
                        if let a = model.approvals.first {
                            Text(a.listLine)
                        } else {
                            Text("A session is waiting for a decision")
                        }
                    }
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                }
                Spacer(minLength: 4)
                Text("Review")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.black)
                    .padding(.horizontal, 16)
                    .frame(height: 34)
                    .background(Palette.orange, in: Capsule())
            }
            .padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityHint("Opens the approval")
    }

    private var title: String {
        let n = model.approvals.count
        return n > 1 ? "\(n) approvals waiting" : "1 approval waiting"
    }
}

/// Banner at the top of Sessions when an agent asked a structured choice (`agenthost__ask_decision`).
private struct DecisionBanner: View {
    let decisions: [AgentDecisionModel]
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            HStack(spacing: 12) {
                Image(systemName: "questionmark.circle.fill")
                    .font(.title3)
                    .foregroundStyle(Color.accentColor)
                VStack(alignment: .leading, spacing: 2) {
                    Text(decisions.count > 1 ? "\(decisions.count) choices waiting" : "Agent needs your choice")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                    if let first = decisions.first {
                        Text(first.title)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                Text("Choose")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 16)
                    .frame(height: 34)
                    .background(Color.accentColor, in: Capsule())
            }
            .padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityHint("Opens the session waiting for your choice")
    }
}

/// A session in the list: the agent's icon, the title, and one status line
/// ("● Your turn · 3m", ending "· #48" once it opened a pull request). The workspace is the section header and the branch
/// and login are in the session's title menu, so the row leaves them out.
struct SessionRow: View {
    @EnvironmentObject private var model: AppModel
    var session: SessionInfo

    private var status: SessionStatus { SessionStatus(state: session.state) }
    private var ended: Bool { status == .ended }

    var body: some View {
        HStack(spacing: 12) {
            AgentBadge(agent: session.agent, dimmed: ended, size: 30)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .foregroundStyle(ended ? Color.secondary : Color.primary)
                    .lineLimit(1)
                HStack(spacing: 5) {
                    if showsBolt {
                        // Runs everything without asking; "Needs you" keeps its dot.
                        Image(systemName: "bolt.fill")
                            .font(.system(size: 10))
                            .foregroundStyle(.orange)
                            .frame(width: 11, height: 11)
                            .accessibilityLabel("Runs without asking")
                    } else {
                        SessionStatusMark(status: status)
                    }
                    Text(subtitle)
                        .font(.footnote)
                        .foregroundStyle(subtitleColor)
                        .lineLimit(1)
                    if session.automationId != nil {
                        // A run of an automation.
                        Image(systemName: "clock.arrow.circlepath")
                            .font(.caption2)
                            .foregroundStyle(Color(uiColor: .tertiaryLabel))
                            .accessibilityLabel("Automation")
                    }
                }
                if let reason = session.stateReason, session.state == SessionStateName.failed {
                    Text(reason)
                        .font(.footnote)
                        .foregroundStyle(Palette.red)
                        .lineLimit(2)
                }
            }
            .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
        .accessibilityValue(agentDisplayName(session.agent))
    }

    private var title: String { model.sessionTitle(session) }

    private var showsBolt: Bool {
        session.runsEverything && (status == .working || status == .yourTurn)
    }

    /// "Your turn · 3m", "Working · 2 agents running", "Needs approval"
    /// (no age while it needs you), then the pull request it opened ("· #48").
    private var subtitle: String {
        guard let pr = session.pullRequest else { return statusLine }
        return "\(statusLine) · #\(pr.number)"
    }

    private var statusLine: String {
        if status == .needsYou { return status.label }
        if status == .working {
            let n = runningSubagentCount(model.transcripts[session.sessionId]?.events ?? [])
            if n > 0 { return "\(status.label) · \(n == 1 ? "1 agent" : "\(n) agents") running" }
        }
        return "\(status.label) · \(shortAge(session.updatedAt))"
    }

    private var subtitleColor: Color {
        switch status {
        case .needsYou, .failed: return status.color
        case .ended: return Color(uiColor: .tertiaryLabel)
        case .working, .yourTurn: return .secondary
        }
    }
}

/// All pending approvals (when more than one is waiting).
struct ApprovalListView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var selected: PendingApprovalModel?

    var body: some View {
        NavigationStack {
            List {
                ForEach(model.approvals) { a in
                    Button {
                        selected = a
                    } label: {
                        HStack(spacing: 12) {
                            if a.isInstall {
                                Image(systemName: a.symbolName)
                                    .font(.system(size: 14, weight: .semibold))
                                    .foregroundStyle(Palette.orange)
                                    .frame(width: 30, height: 30)
                                    .background(Palette.orange.opacity(0.18), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                    .accessibilityHidden(true)
                            } else {
                                ConnectorIcon(id: a.connectorId, name: a.connectorName, size: 30)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                Text(a.listLine)
                                    .font(.body.weight(.medium))
                                    .foregroundStyle(.primary)
                                Text(agentLabel(a)).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
            .overlay {
                if model.approvals.isEmpty {
                    ContentUnavailableView(
                        "Nothing Waiting",
                        systemImage: "checkmark.circle",
                        description: Text("No tool calls are waiting for approval.")
                    )
                }
            }
            .sheet(item: $selected) { a in
                ApprovalView(approvalId: a.approvalId, initial: a)
                .environmentObject(model)
            }
            .navigationTitle("Approvals")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }

    private func agentLabel(_ a: PendingApprovalModel) -> String {
        guard let s = model.session(a.sessionId) else { return "Session \(a.sessionId)" }
        return "\(model.agentLabel(s)) in \(model.workspaceName(s.workspaceId))"
    }
}
