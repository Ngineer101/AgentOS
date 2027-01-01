import AVFoundation
import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// The live transcript of one session, laid out for a narrow screen: glass
/// back and menu buttons, the title (with a menu: agent, workspace, branch,
/// rename) and "status · branch" under it, and the composer at the bottom.
struct SessionView: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String

    var body: some View {
        // The session's attachments outlive this screen, like its draft text,
        // so a pasted screenshot is still there when you come back.
        SessionScreen(sessionId: sessionId, composer: model.composer(for: sessionId))
    }
}

private struct SessionScreen: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String

    @State private var draft = ""
    @State private var actionError: String?
    @State private var archiving: SessionInfo?
    @Environment(\.dismiss) private var dismiss
    @State private var approvalShown: PendingApprovalModel?
    @State private var promptFocused = false
    /// The side questions sheet (`/btw`) and the conversation it shows.
    @State private var showSides = false
    /// The PR-style Changes & line-comment review sheet.
    @State private var showChanges = false
    /// The Pinned Messages & Sections sheet.
    @State private var showPinned = false
    /// Temporarily highlighted message seq after jumping from a pin.
    @State private var highlightedSeq: Int64?
    /// Pending jump target seq (from sticky pin bar or pinned sheet).
    @State private var pendingJumpSeq: Int64?
    @State private var highlightTask: Task<Void, Never>?
    /// The login being signed in from here, after the session failed for want of it.
    @State private var signInTarget: AgentLoginTarget?
    @State private var sideSelection: String?
    /// Something is being dragged over the session (images, files).
    @State private var dropTargeted = false
    @Environment(\.openURL) private var openURL

    // Attachments (protocol 2 hosts) and voice input (iOS dictation).
    /// The session's attachments, kept by the model (`AppModel.composer(for:)`).
    @ObservedObject var composer: ComposerModel
    @StateObject private var dictation = SpeechDictation()
    @State private var showPhotoPicker = false
    @State private var photoItems: [PhotosPickerItem] = []
    @State private var showFileImporter = false
    /// Why voice input can't start, for an alert that offers Settings.
    @State private var voiceAccessProblem: String?
    /// The "Select model" sheet (model, effort, fast mode).
    @State private var showModelSheet = false
    /// "Rename Session…" (an alert with a text field).
    @State private var renaming = false
    @State private var renameText = ""
    /// The subagent whose sheet is open.
    @State private var subagentShown: SubagentRef?
    /// `session.resume` is on its way: one request at a time.
    @State private var resuming = false
    /// Pending fork triggered from the menu or an earlier message cursor.
    @State private var forkRequest: ForkRequest?
    /// Active composer edit mode for an already-sent prompt (protocol 30).
    @State private var editingPrompt: EditingPromptState?
    /// Pending confirmation when submitting an edited prompt and files changed.
    @State private var editConfirm: EditConfirmState?
    /// The host wants the Run Everything warning confirmed (once per host).
    @State private var confirmRunEverything = false
    /// Whether the transcript is currently pinned to its latest message.
    @State private var pinnedToBottom = true
    /// How many grouped transcript items are rendered in the eager `VStack`
    /// (older items sit behind a "Show earlier messages" button so huge
    /// sessions stay fast without relying on `LazyVStack` height estimates).
    @State private var visibleItemLimit = 80

    private var session: SessionInfo? { model.session(sessionId) }
    private var rows: [TranscriptRow] { buildRows(model.transcripts[sessionId]?.events ?? []) }
    private var pending: [OutgoingPrompt] { model.outbox.filter { $0.sessionId == sessionId } }
    /// Messages the host has that still wait for the agent.
    private var queued: [QueuedPrompt] { queuedPrompts(model.transcripts[sessionId]?.events ?? []) }
    private var isQueueHeld: Bool { session?.isQueueHeld ?? false }
    private var isArchived: Bool { session?.isArchived ?? false }
    /// Over (ended, failed or archived) and able to start again where it stopped.
    private var canResume: Bool { session.map { model.canResume($0) } ?? false }
    private var canFork: Bool { session.map { model.canFork($0) } ?? false }
    /// Between turns (or over), with another login to carry it on (protocol 35).
    private var canHandoff: Bool { session.map { model.canHandoff($0) } ?? false }
    private var editablePrompts: Set<Int64> {
        guard model.hostSupportsPromptEdit, model.link.isOnline, let s = session else { return [] }
        return editablePromptSeqs(session: s, events: model.transcripts[sessionId]?.events ?? [])
    }
    private var isTerminal: Bool { SessionStateName.isTerminal(session?.state ?? "") }
    private var isBusy: Bool { SessionStateName.isBusy(session?.state ?? "") }
    private var canPrompt: Bool { model.link.isOnline && !isTerminal }
    /// Writing and sending need no connection: a message sent without one
    /// waits on the phone and goes as soon as the host is reached.
    private var canWrite: Bool { !isTerminal }
    private var sides: [SideConversation] { model.sideConversations(sessionId) }
    private var sessionDecisions: [AgentDecisionModel] {
        model.pendingDecisions.filter { $0.sessionId == sessionId }
    }
    private var queuedReviewCount: Int {
        model.queuedPinCount(for: sessionId)
    }
    private var activePins: [MessagePinModel] {
        model.activeMessagePins(for: sessionId)
    }

    /// "Working…" under the transcript while the agent is quiet (nil while
    /// text streams in, or before there's anything to show it under).
    private func workingLabel(_ rows: [TranscriptRow]) -> String? {
        let queued = queued
        guard model.streaming[sessionId] == nil, !(rows.isEmpty && pending.isEmpty && queued.isEmpty) else { return nil }
        let sending = model.link.isOnline && pending.contains { $0.failure == nil }
        // A message the host has and is about to start counts as on its way;
        // one that is held back does not.
        let starting = !queued.isEmpty && !isQueueHeld
        return quietWork(state: session?.state ?? "", rows: rows, pending: sending || starting)
    }

    /// The question when the draft is a side question (`/btw …`) and the
    /// agent takes them.
    private var sideQuestion: String? {
        guard session?.canAskSideQuestions == true else { return nil }
        let t = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let lower = t.lowercased()
        guard lower == "/btw" || lower.hasPrefix("/btw ") || lower.hasPrefix("/btw\n") else { return nil }
        return String(t.dropFirst(4)).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// The commands to offer for what is typed: `/btw`, the agent's own and
    /// the session's skills, while the message is a slash and a word.
    private var slashItems: [SlashItem] {
        guard canPrompt, let s = session else { return [] }
        return SlashCommands.suggestions(text: draft, sideQuestions: s.canAskSideQuestions, commands: s.commands ?? [])
    }

    /// The command the message starts with, shown as a tinted token.
    private var commandToken: String? {
        guard let s = session else { return nil }
        return SlashCommands.leading(text: draft, sideQuestions: s.canAskSideQuestions, commands: s.commands ?? [])
    }

    /// An approval is waiting that the transcript has no card for (the
    /// request event is not loaded yet): show a banner instead.
    private func approvalBannerNeeded(_ rows: [TranscriptRow]) -> Bool {
        let waiting = model.approvals.filter { $0.sessionId == sessionId }
        if waiting.isEmpty { return session?.state == SessionStateName.waitingApproval && !rows.contains(where: \.isApprovalRequest) }
        let shown = Set(rows.compactMap(\.approvalId))
        return waiting.contains { !shown.contains($0.approvalId) }
    }

    /// The session's title, else "New session".
    private var title: String {
        guard let s = session else { return "Session" }
        return model.sessionTitle(s)
    }

    /// "● Working · ⑂ fix-flaky-resume" with a worktree, else
    /// "● Working · Claude Code (Personal)". The dot has the status's
    /// colour, as in the list. "Your turn" is the resting state, so then
    /// only the detail shows: "⑂ fix-flaky-resume".
    private var subtitle: Text? {
        guard let s = session else { return nil }
        let status = SessionStatus(state: s.state)
        let label = s.isArchived ? "Archived" : status.label
        let dotColor: Color = s.isArchived || status == .ended ? Color(uiColor: .tertiaryLabel) : status.color
        let dot = Text(Image(systemName: "circle.fill"))
            .font(.system(size: 6))
            .foregroundColor(dotColor)
            .baselineOffset(1)
        let detail: Text
        if let branch = s.shortBranch {
            detail = Text(Image(systemName: "arrow.triangle.branch")).font(.caption2) + Text(" \(branch)")
        } else {
            detail = Text(model.agentLoginLabel(s))
        }
        if status == .yourTurn && !s.isArchived { return detail }
        return dot + Text(" \(label) · ") + detail
    }

    /// Plain-text version of `subtitle` for `.navigationSubtitle` on iOS 26+
    /// (accessibility and system bar sizing while `ToolbarItem(placement: .subtitle)`
    /// renders the styled status dot and branch glyph).
    private var plainSubtitle: String {
        guard let s = session else { return "" }
        let status = SessionStatus(state: s.state)
        let label = s.isArchived ? "Archived" : status.label
        let detail = s.shortBranch ?? model.agentLoginLabel(s)
        if status == .yourTurn && !s.isArchived { return detail }
        return "\(label) · \(detail)"
    }

    @ViewBuilder
    private func sessionInfoItems(_ s: SessionInfo) -> some View {
        let who = model.agentAndLogin(s)
        let quick = model.isQuickTasks(s.workspaceId)
        Button {} label: {
            Text(who.agent)
            Text(who.login.map { "\($0) login" } ?? "Default login")
        }
        Button {} label: {
            Text(quick ? "Quick task" : model.workspaceName(s.workspaceId))
            Text(quick ? "A fresh folder of its own" : abbreviatedPath(model.workspace(s.workspaceId)?.path ?? ""))
        }
        if let branch = s.branch {
            Button {} label: {
                Text(branch)
                Text("Own worktree")
                Image(systemName: "arrow.triangle.branch")
            }
        }
        if let origin = s.forkedFrom {
            Button {
                model.openSessionRequest = origin.sessionId
            } label: {
                Text("Forked from \(origin.title ?? "previous session")")
                Text("Open original session")
                Image(systemName: "arrow.triangle.branch")
            }
        }
    }

    @ViewBuilder
    private func sessionDetailActions(_ s: SessionInfo) -> some View {
        if let branch = s.branch {
            Button {
                UIPasteboard.general.string = branch
            } label: {
                Label("Copy Branch Name", systemImage: "doc.on.doc")
            }
        }
        Button {
            startRename()
        } label: {
            Label("Rename Session…", systemImage: "pencil")
        }
        // Archived sessions are read only here.
        .disabled(isArchived || !model.link.isOnline)
    }

    /// The title menu (iOS 17–25): full session title, what the session runs
    /// as and where, then Copy Branch Name and Rename Session….
    @ViewBuilder
    private var titleMenu: some View {
        if let s = session {
            Section(title) {
                sessionInfoItems(s)
            }
            Section {
                sessionDetailActions(s)
            }
        }
    }

    private func startRename() {
        renameText = session?.title ?? ""
        renaming = true
    }

    /// "/home/nico/Code/relay" → "~/Code/relay".
    private func abbreviatedPath(_ path: String) -> String {
        let parts = path.split(separator: "/", omittingEmptySubsequences: false)
        if parts.count >= 3, parts[0].isEmpty, parts[1] == "home" || parts[1] == "Users" {
            return (["~"] + parts.dropFirst(3)).joined(separator: "/")
        }
        return path
    }

    @ViewBuilder
    private var stopTurnButton: some View {
        Button {
            Task { await run { try await model.cancel(sessionId) } }
        } label: {
            Label("Stop Turn", systemImage: "stop.circle")
        }
        .disabled(!model.link.isOnline || !isBusy)
    }

    @ViewBuilder
    private var sessionLifecycleButtons: some View {
        if canFork {
            Button {
                forkRequest = ForkRequest(sessionId: sessionId)
            } label: {
                Label("Fork Session", systemImage: "arrow.triangle.branch")
            }
            .disabled(!model.link.isOnline)
        }
        if canHandoff, let s = session {
            Menu {
                ForEach(model.handoffLogins(s)) { login in
                    Button {
                        Task { await run { try await model.handoff(sessionId, to: login) } }
                    } label: {
                        if login.available {
                            Text(login.label)
                        } else {
                            Text(login.label)
                            Text(login.problem.map { $0.prefix(1).uppercased() + $0.dropFirst() } ?? "Not available")
                        }
                    }
                    .disabled(!login.available)
                }
            } label: {
                Label("Continue With", systemImage: "arrow.left.arrow.right")
            }
            .disabled(!model.link.isOnline)
        }
        if canResume {
            Button {
                resume()
            } label: {
                Label("Resume", systemImage: "play")
            }
            .disabled(!model.link.isOnline || resuming)
        }
        if isArchived {
            Button {
                Task { await run { try await model.unarchive(sessionId) } }
            } label: {
                Label("Unarchive", systemImage: "tray.and.arrow.up")
            }
            .disabled(!model.link.isOnline)
        } else {
            Button {
                archiving = session
            } label: {
                Label("Archive", systemImage: "archivebox")
            }
            .disabled(!model.link.isOnline || session == nil)
        }
    }

    var body: some View {
        transcriptScroller
        .background(Color.black)
        .navigationBarTitleDisplayMode(.inline)
        .sessionTitleBar(title, subtitle: subtitle, plainSubtitle: plainSubtitle) { titleMenu }
        .toolbar {
            if !activePins.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showPinned = true
                    } label: {
                        ZStack(alignment: .topTrailing) {
                            ToolbarIcon(systemName: "pin.fill")
                            Text("\(activePins.count)")
                                .font(.system(size: 9, weight: .bold))
                                .foregroundStyle(.white)
                                .padding(.horizontal, 4)
                                .padding(.vertical, 1)
                                .background(Color.accentColor, in: Capsule())
                                .offset(x: 4, y: -4)
                        }
                    }
                    .accessibilityLabel("Pinned messages")
                    .accessibilityValue("\(activePins.count)")
                }
            }
            if !sides.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        if sideSelection == nil || !sides.contains(where: { $0.id == sideSelection }) {
                            sideSelection = sides.last?.id
                        }
                        showSides = true
                    } label: {
                        ToolbarIcon(systemName: "bubble.left.and.text.bubble.right")
                    }
                    .accessibilityLabel("Side questions")
                    .accessibilityValue("\(sides.count)")
                }
            }
            if session != nil {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showChanges = true
                    } label: {
                        ZStack(alignment: .topTrailing) {
                            ToolbarIcon(systemName: "doc.text.magnifyingglass")
                            if queuedReviewCount > 0 {
                                Circle()
                                    .fill(Color.accentColor)
                                    .frame(width: 8, height: 8)
                                    .offset(x: 2, y: -2)
                            }
                        }
                    }
                    .accessibilityLabel("Changes and Files")
                    .accessibilityValue(queuedReviewCount > 0 ? "\(queuedReviewCount) queued comments" : "")
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    if #available(iOS 26, *) {
                        if let s = session {
                            Section(title) {
                                Menu {
                                    sessionInfoItems(s)
                                } label: {
                                    Label("Session Info", systemImage: "info.circle")
                                }
                                sessionDetailActions(s)
                            }
                        }
                    }
                    Section {
                        stopTurnButton
                    }
                    Section {
                        sessionLifecycleButtons
                    }
                } label: {
                    ToolbarIcon(systemName: "ellipsis")
                }
                .accessibilityLabel("Session actions")
            }
        }
        .archiveFlow($archiving) { dismiss() }
        .forkFlow($forkRequest) { forked in
            model.openSessionRequest = forked.sessionId
        }
        .sheet(isPresented: $showSides) {
            SideQuestionsSheet(sessionId: sessionId, selection: $sideSelection)
                .environmentObject(model)
        }
        .sheet(isPresented: $showChanges) {
            SessionChangesSheet(sessionId: sessionId)
                .environmentObject(model)
        }
        .sheet(isPresented: $showPinned) {
            PinnedMessagesSheet(sessionId: sessionId) { seq in
                pendingJumpSeq = seq
            }
            .environmentObject(model)
        }
        .sheet(item: $approvalShown) { a in
            ApprovalView(approvalId: a.approvalId, initial: a)
                .environmentObject(model)
        }
        .sheet(item: $subagentShown) { ref in
            SubagentSheet(sessionId: sessionId, callId: ref.id)
                .environmentObject(model)
        }
        .sheet(item: $signInTarget) { t in
            AgentSignInView(target: t)
                .environmentObject(model)
        }
        .onAppear {
            // What you typed here before looking at another session.
            if draft.isEmpty, let saved = model.drafts[sessionId] { draft = saved }
            model.open(sessionId)
            model.sessionShown(sessionId)
            Task {
                await model.loadReviewPins(sessionId: sessionId)
                await model.loadMessagePins(sessionId: sessionId)
                await model.refreshDecisions()
            }
            #if DEBUG
            if model.isDemo, DemoData.requestedScreen == .dictating {
                dictation.showDemo(text: DemoData.dictationText)
            }
            if model.isDemo, DemoData.requestedScreen == .paste, composer.attachments.isEmpty {
                composer.showDemoImage(DemoData.pastedImage(), name: "Pasted Image.png")
                draft = "Why does this layout overflow on the iPhone SE?"
            }
            if model.isDemo, DemoData.opensModelSheet {
                showModelSheet = true
            }
            if model.isDemo, DemoData.requestedScreen == .side {
                sideSelection = sides.first?.id
                showSides = true
            }
            if model.isDemo, DemoData.requestedScreen == .btw {
                draft = DemoData.sideDraft
            }
            if model.isDemo, DemoData.requestedScreen == .slash {
                draft = "/"
                promptFocused = true
            }
            if model.isDemo, DemoData.opensRename {
                startRename()
            }
            if model.isDemo, DemoData.opensTitleMenu {
                DemoMenuOpener.openTitleMenu()
            }
            if model.isDemo, let id = DemoData.opensSubagent {
                subagentShown = SubagentRef(id: id)
            }
            #endif
        }
        .onChange(of: draft) { _, text in
            model.drafts[sessionId] = text.isEmpty ? nil : text
        }
        .onDisappear {
            highlightTask?.cancel()
            dictation.cancel()
            model.sessionHidden(sessionId)
        }
        .alert("Rename Session", isPresented: $renaming) {
            TextField(session.map { model.sessionTitle($0) } ?? "Title",
                      text: $renameText)
                .submitLabel(.done)
            Button("Cancel", role: .cancel) {}
            Button("Rename") {
                let t = renameText
                Task { await run { try await model.rename(sessionId, title: t) } }
            }
        } message: {
            Text("Leave it empty to name the session after its workspace.")
        }
        .onChange(of: renameText) { _, t in
            if t.count > RPC.maxSessionTitle { renameText = String(t.prefix(RPC.maxSessionTitle)) }
        }
        .alert("Voice Input Is Off", isPresented: Binding(
            get: { voiceAccessProblem != nil },
            set: { if !$0 { voiceAccessProblem = nil } }
        )) {
            Button("Open Settings") {
                if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(voiceAccessProblem ?? "")
        }
        .alert("Run Everything Without Asking?", isPresented: $confirmRunEverything) {
            Button("Run Everything", role: .destructive) {
                Task {
                    await run { _ = try await model.setApprovalMode(sessionId, .runEverything, confirmed: true) }
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Agents can run any command, install tools and push as you on \(model.hostName), with your logins. A web page or file they read could tell them to do something you didn't want. Force-push, logins and secrets still ask.")
        }
        .confirmationDialog(
            "Revert file changes?",
            isPresented: Binding(
                get: { editConfirm != nil },
                set: { if !$0 { editConfirm = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let c = editConfirm {
                Button("Revert Files & Resend") {
                    submitEdit(c, restoreFiles: true)
                }
                Button("Keep Current Files & Resend") {
                    submitEdit(c, restoreFiles: false)
                }
            }
            Button("Cancel", role: .cancel) {
                editConfirm = nil
            }
        } message: {
            if let c = editConfirm {
                if c.preview.changedFiles > 0 {
                    let n = c.preview.changedFiles
                    Text("\(n) file\(n == 1 ? "" : "s") changed after this message. Revert workspace files back to before this message, or keep your current files?")
                } else {
                    Text("The branch changed after this message. Revert workspace files back to before this message, or keep your current files?")
                }
            }
        }
    }

    // MARK: Composer

    /// In place of the composer for an archived session: read only.
    private var archivedBar: some View {
        VStack(spacing: 8) {
            if let err = actionError {
                Text(err)
                    .font(.footnote)
                    .foregroundStyle(Palette.red)
            }
            Text("Archived — read only")
                .font(.footnote)
                .foregroundStyle(.secondary)
            if canResume {
                // Resume carries on where it stopped; Unarchive only puts it
                // back in the list.
                resumeButton
                Button {
                    Task { await run { try await model.unarchive(sessionId) } }
                } label: {
                    Label("Unarchive", systemImage: "tray.and.arrow.up")
                        .frame(maxWidth: .infinity, minHeight: 36)
                }
                .disabled(!model.link.isOnline)
            } else {
                Button {
                    Task { await run { try await model.unarchive(sessionId) } }
                } label: {
                    Label("Unarchive", systemImage: "tray.and.arrow.up")
                }
                .buttonStyle(CapsuleButtonStyle(fill: .accentColor, height: 50))
                .disabled(!model.link.isOnline)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 8)
        .padding(.bottom, 6)
    }

    /// In place of the message box of a session that has ended or failed:
    /// start it again with its conversation.
    private var endedBar: some View {
        VStack(spacing: 8) {
            if let err = actionError {
                Text(err)
                    .font(.footnote)
                    .foregroundStyle(Palette.red)
            }
            Text(session?.state == SessionStateName.failed ? "This session failed" : "This session has ended")
                .font(.footnote)
                .foregroundStyle(.secondary)
            resumeButton
        }
        .padding(.horizontal, 16)
        .padding(.top, 8)
        .padding(.bottom, 6)
    }

    private var resumeButton: some View {
        Button {
            resume()
        } label: {
            Label(resuming ? "Resuming…" : "Resume", systemImage: "play.fill")
        }
        .buttonStyle(CapsuleButtonStyle(fill: .accentColor, height: 50))
        .disabled(!model.link.isOnline || resuming)
    }

    /// Ask the host to start the session again; once it has, the session is
    /// live and this bar gives way to the message box.
    private func resume() {
        guard !resuming else { return }
        resuming = true
        Task {
            await run { try await model.resume(sessionId) }
            resuming = false
        }
    }

    private var promptBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let err = actionError {
                Text(err)
                    .font(.footnote)
                    .foregroundStyle(Palette.red)
                    .padding(.horizontal, 6)
            }
            let agents = runningAgents
            if !agents.isEmpty && !dictation.isListening && !dictation.isFinishing {
                SubagentsRunningPill(agents: agents) { id in subagentShown = SubagentRef(id: id) }
                    .padding(.leading, 4)
            }
            if dictation.isListening || dictation.isFinishing {
                DictationPanel(
                    dictation: dictation,
                    onCancel: { cancelDictation() },
                    onStop: { stopDictation() }
                )
            } else {
                let commands = slashItems
                if !commands.isEmpty {
                    // A tap writes the command; what it should act on is typed after it.
                    SlashCommandList(items: commands) { item in
                        draft = item.command + " "
                        promptFocused = true
                    }
                }
                composerBox
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, 6)
        .padding(.bottom, 6)
        .photosPicker(
            isPresented: $showPhotoPicker,
            selection: $photoItems,
            maxSelectionCount: max(1, composer.remainingSlots),
            matching: .images
        )
        .onChange(of: photoItems) { _, items in
            guard !items.isEmpty else { return }
            let skipped = composer.addPhotos(items, model: model)
            photoItems = []
            reportSkipped(skipped)
        }
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: [.item],
            allowsMultipleSelection: true
        ) { result in
            switch result {
            case let .success(urls):
                reportSkipped(composer.addFiles(urls, model: model))
            case let .failure(error):
                actionError = userMessage(for: error)
            }
        }
        .sheet(isPresented: $showModelSheet) {
            ModelSheet(sessionId: sessionId, isLive: canPrompt)
                .environmentObject(model)
        }
    }

    /// One rounded box with only what you act on: the attachments, the
    /// field, and a row with attach, dictate, the model and send. (Where
    /// the session works is in the title and its menu.) A leading command
    /// (`/btw`, one of the agent's, a skill) is shown as a tinted token in
    /// the field.
    private var composerBox: some View {
        let shape = RoundedRectangle(cornerRadius: 22, style: .continuous)
        let hasChips = !composer.attachments.isEmpty
        let isEditing = editingPrompt != nil
        return VStack(alignment: .leading, spacing: 0) {
            if isEditing {
                HStack(spacing: 8) {
                    Image(systemName: "pencil")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("Editing message")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(Color.accentColor)
                        Text("Rewinds conversation to this point")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Cancel") { cancelEditingPrompt() }
                        .font(.caption.weight(.medium))
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(Color.accentColor.opacity(0.10))
                Divider()
            }
            if hasChips {
                AttachmentChipsRow(attachments: composer.attachments) { composer.remove($0) }
                    .contentMargins(.horizontal, 12, for: .scrollContent)
                    .padding(.top, 12)
            }
            ComposerTextView(
                text: $draft,
                isFocused: $promptFocused,
                placeholder: placeholder,
                isEnabled: canWrite,
                insets: UIEdgeInsets(top: (hasChips || isEditing) ? 6 : 13, left: 16, bottom: 6, right: 16),
                tokenPrefix: commandToken,
                onPasteItems: canAttach ? { providers in
                    reportSkipped(composer.addItemProviders(providers, model: model))
                } : nil
            )
            composerControls
                .padding(.leading, 6)
                .padding(.trailing, 8)
                .padding(.bottom, 8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: .secondarySystemBackground), in: shape)
        .clipShape(shape)
        .overlay(shape.strokeBorder(isEditing ? Color.accentColor.opacity(0.55) : Color.white.opacity(0.1), lineWidth: isEditing ? 1 : 0.5))
        .contentShape(shape)
        .onTapGesture {
            if canWrite { promptFocused = true }
        }
    }

    private var canSetApprovalMode: Bool {
        guard let s = session else { return false }
        return model.canSetApprovalMode(s)
    }

    /// "When Claude Code needs your OK": Ask, Ask Less or Run Everything,
    /// for the + menu and the bolt.
    @ViewBuilder
    private var approvalModeSection: some View {
        if let s = session, model.canSetApprovalMode(s) {
            Section {
                Picker(selection: Binding(
                    get: { s.approvalMode },
                    set: { chooseApprovalMode($0) }
                )) {
                    ForEach(ApprovalMode.allCases, id: \.self) { mode in
                        Label {
                            Text(mode.title)
                            if let sub = mode.subtitle { Text(sub) }
                        } icon: {
                            if mode == .runEverything { Image(systemName: "bolt.fill") }
                        }
                        .tag(mode)
                    }
                } label: {
                    Text("Approvals")
                }
                .pickerStyle(.inline)
            } header: {
                Text("When \(agentDisplayName(s.agent)) needs your OK")
            }
        }
    }

    private func chooseApprovalMode(_ mode: ApprovalMode) {
        guard mode != session?.approvalMode else { return }
        Task {
            await run {
                let done = try await model.setApprovalMode(sessionId, mode)
                if !done { confirmRunEverything = true }
            }
        }
    }

    private var composerControls: some View {
        HStack(spacing: 2) {
            if model.hostSupportsMedia || canSetApprovalMode {
                Menu {
                    approvalModeSection
                    if model.hostSupportsMedia {
                        Section {
                            Button {
                                showPhotoPicker = true
                            } label: {
                                Label("Photo Library", systemImage: "photo.on.rectangle")
                            }
                            Button {
                                showFileImporter = true
                            } label: {
                                Label("Files", systemImage: "folder")
                            }
                        }
                        .disabled(composer.remainingSlots == 0)
                    }
                } label: {
                    Image(systemName: "plus")
                        .font(.title3)
                        .foregroundStyle(.primary)
                        .frame(width: 36, height: 36)
                        .contentShape(Circle())
                }
                .tint(.primary)
                .disabled(!canPrompt || (!canSetApprovalMode && composer.remainingSlots == 0))
                .accessibilityLabel("Attach")
            }
            // iOS dictation on the phone: works with any host.
            Button {
                micTapped()
            } label: {
                Image(systemName: "mic")
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(width: 36, height: 36)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .disabled(!canPrompt || dictation.isStarting)
            .accessibilityLabel("Dictate")

            // In Run Everything: a bolt beside the mic, opening the same choice.
            if canSetApprovalMode, session?.runsEverything == true {
                Menu {
                    approvalModeSection
                } label: {
                    Image(systemName: "bolt.fill")
                        .font(.body)
                        .foregroundStyle(.orange)
                        .frame(width: 36, height: 36)
                        .contentShape(Circle())
                }
                .tint(.orange)
                .disabled(!canPrompt)
                .accessibilityLabel("Runs everything without asking")
                .accessibilityHint("Choose when the agent asks first")
            }

            Spacer(minLength: 8)

            if let s = session, let chip = ModelChip(session: s) {
                Button {
                    showModelSheet = true
                } label: {
                    chip
                }
                .buttonStyle(.plain)
                .disabled(!canPrompt)
                .padding(.trailing, 6)
            }

            if session?.state == SessionStateName.running && draft.isEmpty && composer.attachments.isEmpty && editingPrompt == nil {
                Button {
                    Task { await run { try await model.cancel(sessionId) } }
                } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 13, weight: .bold))
                        .foregroundStyle(.black)
                        .frame(width: 32, height: 32)
                        .background(Color.white, in: Circle())
                }
                .buttonStyle(.plain)
                .disabled(!model.link.isOnline)
                .accessibilityLabel("Stop turn")
            } else {
                Button {
                    send()
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(.black)
                        .frame(width: 32, height: 32)
                        .background(Color.white, in: Circle())
                        .opacity(canSend ? 1 : 0.3)
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
                .accessibilityLabel(sideQuestion != nil ? "Ask side question" : "Send")
            }
        }
    }

    /// Subagents still at work (none once the session has stopped).
    private var runningAgents: [SubagentRun] {
        guard !isTerminal, !isArchived else { return [] }
        return rows.compactMap { if case let .subagent(a) = $0, a.isRunning { return a }; return nil }
    }

    private var canSend: Bool {
        guard canWrite else { return false }
        // A side question or an edit is answered by the host at once: those
        // wait for the connection instead of being queued.
        if sideQuestion != nil || editingPrompt != nil, !model.link.isOnline { return false }
        if let q = sideQuestion { return !q.isEmpty }
        guard !composer.isUploading else { return false }
        return !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !composer.ready.isEmpty
    }

    /// The scrolling transcript with its drop target and the composer (or
    /// archived bar) under it. Kept out of `body`, like `transcript`, so
    /// each part is type-checked on its own.
    private var transcriptScroller: some View {
        let rows = self.rows
        let working = workingLabel(rows)
        return ScrollViewReader { proxy in
            ScrollView {
                transcript(rows, working: working)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .padding(.bottom, 12)
            }
            .scrollDismissesKeyboard(.interactively)
            .startsAtBottom()
            .pinsToBottom(proxy, pinned: $pinnedToBottom)
            .modifier(FollowsBottom(
                proxy: proxy, pinned: $pinnedToBottom, rowCount: rows.count,
                streamingText: model.streaming[sessionId]?.text,
                pendingCount: pending.count, working: working))
            .onDrop(of: [UTType.image, .fileURL, .data], isTargeted: $dropTargeted, perform: attachDropped)
            .overlay { dropOverlay }
            .topGlassBar {
                if !activePins.isEmpty {
                    SessionPinnedBar(
                        pins: activePins,
                        onJump: { seq in pendingJumpSeq = seq },
                        onOpenSheet: { showPinned = true }
                    )
                }
            }
            .bottomGlassBar { bottomBar }
            .onChange(of: pendingJumpSeq) { _, target in
                guard let seq = target else { return }
                pendingJumpSeq = nil
                jumpToMessage(seq: seq, rows: rows, proxy: proxy)
            }
        }
    }

    private func jumpToMessage(seq: Int64, rows: [TranscriptRow], proxy: ScrollViewProxy) {
        let allItems = groupActivity(rows)
        let targetId = "e\(seq)"
        var expanded = false
        if let idx = allItems.firstIndex(where: { item in
            switch item {
            case let .row(r): return r.eventSeq == seq || r.id == targetId
            case let .activity(_, group): return group.contains { $0.eventSeq == seq }
            }
        }) {
            let needed = allItems.count - idx + 8
            if needed > visibleItemLimit {
                visibleItemLimit = needed
                expanded = true
            }
        }
        pinnedToBottom = false
        let scrollAction = {
            withAnimation(.easeInOut(duration: 0.3)) {
                proxy.scrollTo(targetId, anchor: .center)
            }
        }
        if expanded {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.06) {
                scrollAction()
            }
        } else {
            scrollAction()
        }
        highlightTask?.cancel()
        highlightedSeq = seq
        highlightTask = Task { @MainActor in
            try? await Task.sleep(for: .seconds(2.2))
            if !Task.isCancelled && highlightedSeq == seq {
                highlightedSeq = nil
            }
        }
    }

    @ViewBuilder
    private var bottomBar: some View {
        if isArchived {
            archivedBar
        } else if isTerminal && canResume {
            endedBar
        } else {
            promptBar
        }
    }

    /// The transcript itself: status cards, rows, what is streaming and
    /// pending, and the bottom anchor `scrollToBottom` aims at. Kept out of
    /// `body` so the compiler type-checks it on its own.
    ///
    /// Uses an eager `VStack` (bounded to the latest `visibleItemLimit` grouped
    /// items) rather than `LazyVStack`: `LazyVStack` guesses heights for
    /// unmeasured rows above the viewport, which on heterogeneous transcripts
    /// (tall Markdown replies mixed with 1-line tool summaries) causes
    /// `defaultScrollAnchor(.bottom)` / `scrollTo("bottom")` to overshoot into
    /// a blank black area until the user manually scrolls up.
    @ViewBuilder
    private func transcript(_ rows: [TranscriptRow], working: String?) -> some View {
        let allItems = groupActivity(rows)
        let hiddenCount = max(0, allItems.count - visibleItemLimit)
        let visibleItems = hiddenCount > 0 ? Array(allItems.suffix(visibleItemLimit)) : allItems
        VStack(alignment: .leading, spacing: 14) {
            if model.showsConnectionStatus {
                ConnectionStatusRow().statusCard()
            }
            if approvalBannerNeeded(rows) {
                ApprovalStatusRow(sessionId: sessionId) { first in
                    if let a = first { approvalShown = a } else {
                        Task { await model.refreshApprovals() }
                    }
                }
                .statusCard()
            }
            if rows.isEmpty && pending.isEmpty && queued.isEmpty {
                Group {
                    if model.link.isOnline {
                        if isTerminal || model.isDemo {
                            Text("No messages yet")
                                .foregroundStyle(.secondary)
                        } else {
                            ProgressView()
                        }
                    } else {
                        ContentUnavailableView(
                            "No Cached Transcript",
                            systemImage: "text.bubble",
                            description: Text("It will load when the host is reachable.")
                        )
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.top, 40)
            }
            if hiddenCount > 0 {
                Button {
                    visibleItemLimit += 80
                } label: {
                    Label("Show earlier messages (\(hiddenCount))", systemImage: "arrow.up")
                        .font(.caption)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .frame(maxWidth: .infinity)
            }
            ForEach(visibleItems) { item in
                switch item {
                case let .row(row):
                    TranscriptRowView(
                        sessionId: sessionId,
                        row: row,
                        canFork: canFork && model.link.isOnline,
                        editablePrompts: editablePrompts,
                        editingPromptSeq: editingPrompt?.promptSeq,
                        highlightedSeq: highlightedSeq,
                        onApproval: { a in approvalShown = a },
                        onSubagent: { id in subagentShown = SubagentRef(id: id) },
                        onSignIn: { t in signInTarget = t },
                        onForkCursor: { cid in forkRequest = ForkRequest(sessionId: sessionId, cursorId: cid) },
                        onOpenSession: { id in model.openSessionRequest = id },
                        onEditPrompt: { seq, text, atts in beginEditingPrompt(seq: seq, text: text, attachments: atts) },
                        onQuickReply: canWrite ? { text in
                            withAnimation(.spring(duration: 0.4, bounce: 0.2)) {
                                model.sendPrompt(sessionId: sessionId, text: text, attachments: [])
                            }
                        } : nil
                    )
                case let .activity(_, group):
                    ActivityGroupRow(rows: group)
                }
            }
            if let s = model.streaming[sessionId] {
                StreamingRow(streaming: s)
            }
            // The turn's "Working…" stays with the turn: above what waits behind it.
            if isBusy, let working {
                WorkingRow(label: working)
            }
            queuedRows
            ForEach(pending) { p in
                PendingPromptRow(prompt: p)
                    .transition(.promptSent)
            }
            if !isBusy, let working {
                WorkingRow(label: working)
            }
            ForEach(sessionDecisions) { decision in
                SessionDecisionCard(decision: decision) { err in
                    actionError = err
                }
            }
            Color.clear.frame(height: 1).id("bottom")
        }
    }

    /// Messages waiting for the agent. Queued behind a turn or held back, each
    /// can still be edited or removed; otherwise the agent is about to get it,
    /// and it looks sent.
    @ViewBuilder
    private var queuedRows: some View {
        let queued = queued
        let held = isQueueHeld
        if held && !queued.isEmpty {
            HStack(spacing: 10) {
                Text(queued.count == 1
                    ? "This message is waiting: the turn before it didn’t finish."
                    : "These \(queued.count) messages are waiting: the turn before them didn’t finish.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.trailing)
                    .frame(maxWidth: .infinity, alignment: .trailing)
                Button("Send Now") {
                    Task { await run { try await model.resumeQueue(sessionId) } }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(!model.link.isOnline)
            }
        }
        ForEach(queued) { q in
            QueuedPromptRow(
                sessionId: sessionId,
                prompt: q,
                marked: isBusy || held,
                canChange: canPrompt,
                onEdit: {
                    Task {
                        await run {
                            try await model.removeQueuedPrompt(sessionId: sessionId, seq: q.seq)
                            // Out of the queue: its words go where they can be changed.
                            draft = draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? q.text : draft + "\n\n" + q.text
                            promptFocused = true
                        }
                    }
                },
                onRemove: {
                    Task { await run { try await model.removeQueuedPrompt(sessionId: sessionId, seq: q.seq) } }
                }
            )
        }
    }

    /// Images and files dropped on the session join the composer's attachments.
    @MainActor
    private func attachDropped(_ providers: [NSItemProvider]) -> Bool {
        guard canAttach else { return false }
        reportSkipped(composer.addItemProviders(providers, model: model))
        return true
    }

    @ViewBuilder
    private var dropOverlay: some View {
        if dropTargeted && canAttach {
            RoundedRectangle(cornerRadius: 24, style: .continuous)
                .strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 2, dash: [8, 6]))
                .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                .overlay(Label("Drop to Attach", systemImage: "paperclip").font(.headline))
                .padding(12)
                .allowsHitTesting(false)
        }
    }

    /// Attachments: hosts on protocol 2, while the session takes prompts.
    private var canAttach: Bool {
        model.hostSupportsMedia && canPrompt && composer.remainingSlots > 0
    }

    /// A prompt, or a side question for `/btw …` (attachments stay for the
    /// next prompt: side questions take none).
    private func send() {
        if let editing = editingPrompt {
            let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
            let attachments = composer.ready
            guard !text.isEmpty || !attachments.isEmpty else { return }
            let seq = editing.promptSeq
            Task {
                await run {
                    let preview = try await model.editPreview(sessionId, promptSeq: seq)
                    guard preview.canEdit else {
                        actionError = preview.reason ?? "This message cannot be edited."
                        return
                    }
                    let req = EditConfirmState(
                        promptSeq: seq,
                        text: text,
                        attachments: attachments,
                        preview: preview
                    )
                    if preview.hasCheckpoint && preview.filesChanged {
                        editConfirm = req
                    } else {
                        submitEdit(req, restoreFiles: false)
                    }
                }
            }
            return
        }
        if let q = sideQuestion {
            let text = draft
            draft = ""
            Task {
                do {
                    let sid = try await model.sideAsk(sessionId: sessionId, sideId: nil, text: q)
                    actionError = nil
                    sideSelection = sid
                    showSides = true
                } catch {
                    if draft.isEmpty { draft = text }
                    actionError = userMessage(for: error)
                }
            }
            return
        }
        // Only the new bubble (and "Working…") animates, not the composer.
        withAnimation(.spring(duration: 0.4, bounce: 0.2)) {
            model.sendPrompt(sessionId: sessionId, text: draft, attachments: composer.ready)
        }
        draft = ""
        composer.clear()
    }

    @MainActor
    private func reportSkipped(_ count: Int) {
        if count > 0 {
            actionError = "Up to \(RPC.maxAttachments) attachments per prompt; \(count) left out."
        }
    }

    @MainActor
    private func micTapped() {
        Task {
            switch await SpeechDictation.requestAccess() {
            case .granted:
                startDictation()
            case let .denied(why):
                voiceAccessProblem = why
            case let .unavailable(why):
                actionError = why
            }
        }
    }

    @MainActor
    private func startDictation() {
        guard canPrompt, !dictation.isListening, !dictation.isFinishing, !dictation.isStarting else { return }
        dictation.onAutoStop = { stopDictation() }
        Task {
            do {
                try await dictation.start(vocabulary: dictationVocabulary)
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                actionError = nil
            } catch {
                actionError = "Dictation failed: \(userMessage(for: error))"
            }
        }
    }

    /// Names you're likely to say here, as hints to the recognizer: this
    /// session's title and agent, then every workspace.
    private var dictationVocabulary: [String] {
        var words: [String] = []
        if let s = session {
            words.append(model.sessionTitle(s))
            words.append(model.agentLabel(s))
        }
        words += model.workspaces.map(\.name)
        return words
    }

    @MainActor
    private func cancelDictation() {
        dictation.cancel()
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
    }

    /// Stop, and add the recognized text to the draft.
    @MainActor
    private func stopDictation() {
        guard dictation.isListening else { return }
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        Task {
            let text = await dictation.stop().trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty {
                actionError = "No speech was recognized."
            } else {
                actionError = nil
                if draft.isEmpty || draft.hasSuffix(" ") || draft.hasSuffix("\n") {
                    draft += text
                } else {
                    draft += " " + text
                }
            }
            promptFocused = true
        }
    }

    private var placeholder: String {
        if isTerminal { return "This session has ended" }
        switch model.link {
        case .online: return "Message"
        case .connecting, .disconnected: return "Connecting…"
        case .hostOffline: return "Host offline"
        default: return "Offline"
        }
    }

    private func beginEditingPrompt(seq: Int64, text: String, attachments: [AttachmentInfo]) {
        let savedDraft = editingPrompt?.savedDraft ?? draft
        let savedAttachments = editingPrompt?.savedAttachments ?? composer.attachments
        editConfirm = nil
        editingPrompt = EditingPromptState(
            promptSeq: seq,
            savedDraft: savedDraft,
            savedAttachments: savedAttachments
        )
        draft = text
        composer.replace(with: attachments)
        promptFocused = true
    }

    private func cancelEditingPrompt() {
        editConfirm = nil
        guard let ed = editingPrompt else { return }
        editingPrompt = nil
        draft = ed.savedDraft
        composer.restore(ed.savedAttachments)
    }

    private func submitEdit(_ req: EditConfirmState, restoreFiles: Bool) {
        editConfirm = nil
        let prevEditing = editingPrompt
        editingPrompt = nil
        draft = ""
        composer.clear()
        Task {
            do {
                try await model.editPrompt(
                    sessionId: sessionId,
                    promptSeq: req.promptSeq,
                    text: req.text,
                    attachments: req.attachments,
                    restoreFiles: restoreFiles
                )
                actionError = nil
            } catch {
                if draft.isEmpty {
                    editingPrompt = prevEditing
                    draft = req.text
                    composer.replace(with: req.attachments)
                }
                actionError = userMessage(for: error)
            }
        }
    }

    private func run(_ op: @escaping () async throws -> Void) async {
        do {
            try await op()
            actionError = nil
        } catch {
            actionError = userMessage(for: error)
        }
    }
}

private struct EditingPromptState {
    var promptSeq: Int64
    var savedDraft: String
    var savedAttachments: [ComposerAttachment]
}

private struct EditConfirmState {
    var promptSeq: Int64
    var text: String
    var attachments: [AttachmentInfo]
    var preview: SessionEditPreviewModel
}

// MARK: - Title bar

extension View {
    /// The session's title and styled subtitle in the navigation bar.
    /// On iOS 26+, uses the native inline `.navigationTitle`,
    /// `.navigationSubtitle`, and `ToolbarItem(placement: .subtitle)` so the
    /// system navigation bar handles alignment, truncation, and Liquid Glass
    /// spacing between the back button and trailing controls without triggering
    /// `.toolbarTitleMenu`'s overflow collapsing. Falls back to a width-capped
    /// principal `Menu` on iOS 17–25.
    @ViewBuilder
    func sessionTitleBar<M: View>(
        _ title: String,
        subtitle: Text?,
        plainSubtitle: String,
        @ViewBuilder menu: () -> M
    ) -> some View {
        if #available(iOS 26, *) {
            navigationTitle(title)
                .navigationSubtitle(plainSubtitle)
                .toolbar {
                    if let subtitle {
                        ToolbarItem(placement: .subtitle) {
                            subtitle
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                    }
                }
        } else {
            let content = menu()
            navigationTitle(title)
                .toolbar {
                    SessionTitleItem(title: title, subtitle: subtitle, menu: content)
                }
        }
    }
}

/// The principal toolbar item of `sessionTitleBar` on iOS 17–25, before
/// native inline navigation subtitles and `ToolbarItem(placement: .subtitle)`.
struct SessionTitleItem<M: View>: ToolbarContent {
    let title: String
    let subtitle: Text?
    let menu: M

    var body: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            Menu {
                menu
            } label: {
                VStack(spacing: 1) {
                    HStack(spacing: 4) {
                        Text(title)
                            .font(.headline)
                            .lineLimit(1)
                            .truncationMode(.tail)
                        Image(systemName: "chevron.down")
                            .font(.caption2.weight(.bold))
                            .foregroundStyle(.secondary)
                    }
                    if let subtitle {
                        subtitle
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                }
                .foregroundStyle(.primary)
                .padding(.horizontal, 8)
                .frame(maxWidth: 200)
                .clipped()
                .contentShape(Rectangle())
            }
            .accessibilityHint("Shows the session's details")
        }
    }
}

#if DEBUG
/// Screenshots: open the navigation bar's title menu, which can't be
/// opened from code otherwise. DEBUG builds only.
enum DemoMenuOpener {
    @MainActor
    static func openTitleMenu(attempt: Int = 0) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
            guard let window = UIApplication.shared.connectedScenes
                .compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first else { return }
            let target = window.bounds.width / 2
            var best: (UIView, UIContextMenuInteraction, CGFloat)?
            func visit(_ v: UIView) {
                if let i = v.interactions.compactMap({ $0 as? UIContextMenuInteraction }).first {
                    let f = v.convert(v.bounds, to: window)
                    if f.minY < 140, f.width < window.bounds.width * 0.8 {
                        let d = abs(f.midX - target)
                        if best == nil || d < best!.2 { best = (v, i, d) }
                    }
                }
                v.subviews.forEach(visit)
            }
            visit(window)
            guard let (view, interaction, _) = best else {
                if attempt < 5 { openTitleMenu(attempt: attempt + 1) }
                return
            }
            let sel = NSSelectorFromString("_presentMenuAtLocation:")
            if interaction.responds(to: sel) {
                typealias Present = @convention(c) (AnyObject, Selector, CGPoint) -> Void
                let imp = interaction.method(for: sel)
                unsafeBitCast(imp, to: Present.self)(interaction, sel, CGPoint(x: view.bounds.midX, y: 0))
            } else if #available(iOS 17.4, *), let control = view as? UIControl {
                control.performPrimaryAction()
            }
        }
    }
}
#endif
