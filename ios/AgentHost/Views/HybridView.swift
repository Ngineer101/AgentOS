import SwiftUI

/// Unified Hybrid Workspace for iPhone: Semantic Zoom (`L0 Decisions` · `L1 Canvas` ·
/// `L2 Trace`) over AgentOS's real sessions, host approvals, untrusted agent choices,
/// and host-synced spatial review pins.
///
/// Styled with the app's native system tokens (`systemGroupedBackground`, `Palette.cell`,
/// `CapsuleButtonStyle`, `AgentBadge`, `SessionStatusMark`, concentric 16pt/12pt continuous
/// corners, and native segmented Picker) so it matches the rest of the iOS app.
///
/// Security invariants:
/// - Host security approvals (`PendingApprovalModel`) NEVER allow swipe-to-approve:
///   they require explicit tap confirmation, show host-verified parameters, and block
///   `desktop_only` proposals with a clear "Approve on local desktop" notice.
/// - Agent choices (`AgentDecisionModel`) are visibly distinct (accent untrusted choice)
///   and carry zero host privilege.
enum MobileHybridAltitude: String, CaseIterable, Identifiable {
    case l0Decisions = "L0"
    case l1Canvas = "L1"
    case l2Trace = "L2"

    var id: String { rawValue }
}

struct HybridWorkspaceView: View {
    @EnvironmentObject private var model: AppModel
    @State private var altitude: MobileHybridAltitude = .l0Decisions
    @State private var selectedSessionId: String?
    @State private var selectedOptionByDecision: [String: String] = [:]
    @State private var decisionNote = ""
    @State private var pinPath = ""
    @State private var pinLines = ""
    @State private var pinNote = ""
    @State private var actionError: String?
    @State private var fileTargets: [HybridFileTarget] = []
    @State private var activeBranch: String?
    @State private var loadingFiles = false

    private let quickDirectives = ["Append delta", "Add test", "Simplify", "Revert"]

    private var liveSessions: [SessionInfo] {
        model.sessions.filter { !$0.isArchived }
    }

    private var activeSession: SessionInfo? {
        if let id = selectedSessionId, let found = model.session(id) {
            return found
        }
        return liveSessions.first
    }

    private var blockingCount: Int {
        model.approvals.count + model.pendingDecisions.count
    }

    private var canAddPin: Bool {
        !pinPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !pinNote.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        VStack(spacing: 0) {
            altitudeHeader
            Group {
                switch altitude {
                case .l0Decisions:
                    l0DecisionStack
                case .l1Canvas:
                    l1ArtifactCanvas
                case .l2Trace:
                    l2LiveTrace
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
        .navigationTitle("Hybrid")
        .navigationBarTitleDisplayMode(.inline)
        .task {
            await model.refreshDecisions()
            if let sid = activeSession?.sessionId {
                selectedSessionId = sid
                await loadSessionCanvas(sid)
            }
        }
        .onChange(of: selectedSessionId) { _, newId in
            guard let sid = newId else { return }
            Task { await loadSessionCanvas(sid) }
        }
        .onChange(of: altitude) { _, newAlt in
            if newAlt == .l1Canvas, let sid = activeSession?.sessionId {
                Task { await loadSessionCanvas(sid) }
            }
        }
        .alert("Action failed", isPresented: Binding(
            get: { actionError != nil },
            set: { if !$0 { actionError = nil } }
        )) {
            Button("OK", role: .cancel) { actionError = nil }
        } message: {
            Text(actionError ?? "")
        }
    }

    private func loadSessionCanvas(_ sessionId: String) async {
        loadingFiles = true
        async let pinsLoad: Void = model.loadReviewPins(sessionId: sessionId)
        async let filesLoad = model.fetchHybridFileTargets(sessionId: sessionId)
        _ = await pinsLoad
        let (branch, targets) = await filesLoad
        guard activeSession?.sessionId == sessionId else { return }
        activeBranch = branch
        fileTargets = targets
        loadingFiles = false
    }

    // MARK: - Altitude Switcher

    private var altitudeHeader: some View {
        Picker("Altitude", selection: $altitude.animation(.snappy(duration: 0.22))) {
            Text(blockingCount > 0 ? "L0 · \(blockingCount)" : "L0 Decisions")
                .tag(MobileHybridAltitude.l0Decisions)
            Text("L1 Canvas")
                .tag(MobileHybridAltitude.l1Canvas)
            Text("L2 Trace")
                .tag(MobileHybridAltitude.l2Trace)
        }
        .pickerStyle(.segmented)
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 10)
    }

    // MARK: - State 1: L0 Session Strip + Decision Stack

    private var l0DecisionStack: some View {
        ScrollView {
            VStack(spacing: 16) {
                if !liveSessions.isEmpty {
                    ambientSessionStrip
                }

                if model.approvals.isEmpty && model.pendingDecisions.isEmpty {
                    ContentUnavailableView {
                        Label("Decision Stack Clear", systemImage: "checkmark.circle")
                    } description: {
                        Text("No host approvals or agent choices need your input right now.")
                    } actions: {
                        if activeSession != nil {
                            HStack(spacing: 10) {
                                Button("Open L1 Canvas") {
                                    altitude = .l1Canvas
                                }
                                .buttonStyle(.borderedProminent)
                                .buttonBorderShape(.capsule)

                                Button("L2 Trace") {
                                    altitude = .l2Trace
                                }
                                .buttonStyle(.bordered)
                                .buttonBorderShape(.capsule)
                            }
                        }
                    }
                    .padding(.vertical, 28)
                    .frame(maxWidth: .infinity)
                    .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                } else {
                    // Host security approvals first: amber, tap-only confirmation.
                    ForEach(model.approvals) { approval in
                        hostApprovalCard(approval)
                    }
                    // Untrusted agent choices: accent, clearly separated from host approvals.
                    ForEach(model.pendingDecisions) { decision in
                        agentForkCard(decision)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 24)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    private var ambientSessionStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 10) {
                ForEach(liveSessions.prefix(12)) { s in
                    let isSelected = activeSession?.sessionId == s.sessionId
                    let status = SessionStatus(state: s.state)
                    let hasApproval = model.approvals.contains { $0.sessionId == s.sessionId }
                    let hasFork = model.pendingDecisions.contains { $0.sessionId == s.sessionId }
                    let pinCount = model.queuedPinCount(for: s.sessionId)

                    Button {
                        selectedSessionId = s.sessionId
                        altitude = .l1Canvas
                    } label: {
                        HStack(spacing: 10) {
                            AgentBadge(agent: s.agent, dimmed: status == .ended, size: 28)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(model.sessionTitle(s))
                                    .font(.subheadline.weight(isSelected ? .semibold : .medium))
                                    .foregroundStyle(.primary)
                                    .lineLimit(1)
                                HStack(spacing: 5) {
                                    SessionStatusMark(status: hasApproval ? .needsYou : status)
                                    Text(sessionRailSubtitle(hasApproval: hasApproval, hasFork: hasFork, pinCount: pinCount, status: status))
                                        .font(.caption)
                                        .foregroundStyle(hasApproval ? Palette.orange : (hasFork ? Color.accentColor : .secondary))
                                        .lineLimit(1)
                                }
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 10)
                        .frame(minWidth: 148, maxWidth: 200, alignment: .leading)
                        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(
                                    isSelected ? Color.accentColor.opacity(0.65) : Color.clear,
                                    lineWidth: 1.5
                                )
                        )
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func sessionRailSubtitle(hasApproval: Bool, hasFork: Bool, pinCount: Int, status: SessionStatus) -> String {
        if hasApproval { return "Needs approval" }
        if hasFork { return "Pick option" }
        if pinCount > 0 { return "\(pinCount) pin\(pinCount == 1 ? "" : "s")" }
        switch status {
        case .working: return "Running"
        case .needsYou: return "Needs you"
        case .failed: return "Failed"
        case .yourTurn: return "Idle"
        case .ended: return "Ended"
        }
    }

    private func hostApprovalCard(_ approval: PendingApprovalModel) -> some View {
        let desktopOnly = approval.arguments["desktop_only"].bool == true
        return VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Label("Host Approval", systemImage: "shield.lefthalf.filled")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Palette.orange)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Palette.orange.opacity(0.15), in: Capsule())
                Spacer(minLength: 8)
                Text(approval.tool)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(approval.summary ?? approval.tool)
                    .font(.headline)
                    .foregroundStyle(.primary)
                Text("Tap-only host security boundary. Swipe is disabled for credentialed actions.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }

            if desktopOnly {
                HStack(spacing: 8) {
                    Image(systemName: "desktopcomputer")
                    Text("Approve on local desktop")
                        .font(.subheadline.weight(.medium))
                }
                .foregroundStyle(Palette.orange)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(Palette.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            }

            HStack(spacing: 10) {
                Button("Deny", role: .destructive) {
                    Task {
                        do {
                            try await model.respond(approval.approvalId, approve: false)
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                }
                .buttonStyle(CapsuleButtonStyle(fill: Palette.red.opacity(0.14), foreground: Palette.red, height: 44))

                if !desktopOnly {
                    Button("Approve Once") {
                        Task {
                            do {
                                try await model.respond(approval.approvalId, approve: true)
                            } catch {
                                actionError = error.localizedDescription
                            }
                        }
                    }
                    .buttonStyle(CapsuleButtonStyle(fill: .accentColor, foreground: .white, height: 44))
                }
            }
        }
        .padding(16)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Palette.orange.opacity(0.35), lineWidth: 1)
        )
    }

    private func agentForkCard(_ decision: AgentDecisionModel) -> some View {
        let picked = selectedOptionByDecision[decision.decisionId]
            ?? decision.options.first(where: { $0.recommended == true })?.id
            ?? decision.options.first?.id

        return VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text("Agent Choice")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Color.accentColor.opacity(0.15), in: Capsule())
                Spacer(minLength: 8)
                Button("Inspect L1") {
                    selectedSessionId = decision.sessionId
                    altitude = .l1Canvas
                }
                .font(.footnote.weight(.medium))
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(decision.title)
                    .font(.headline)
                    .foregroundStyle(.primary)
                Text(decision.summary)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }

            VStack(spacing: 8) {
                ForEach(decision.options) { opt in
                    let selected = picked == opt.id
                    Button {
                        selectedOptionByDecision[decision.decisionId] = opt.id
                    } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                .font(.body)
                                .foregroundStyle(selected ? Color.accentColor : .secondary)
                                .padding(.top, 1)
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(opt.label)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    if opt.recommended == true {
                                        Text("Recommended")
                                            .font(.caption2.weight(.semibold))
                                            .padding(.horizontal, 7)
                                            .padding(.vertical, 2)
                                            .background(Palette.green.opacity(0.16), in: Capsule())
                                            .foregroundStyle(Palette.green)
                                    }
                                }
                                if let summary = opt.summary, !summary.isEmpty {
                                    Text(summary)
                                        .font(.footnote)
                                        .foregroundStyle(.secondary)
                                }
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            selected ? Color.accentColor.opacity(0.12) : Color(uiColor: .tertiarySystemGroupedBackground),
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(selected ? Color.accentColor : Color.clear, lineWidth: 1.5)
                        )
                    }
                    .buttonStyle(.plain)
                }
            }

            TextField("Optional steering note…", text: $decisionNote, axis: .vertical)
                .lineLimit(1...3)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(
                    Color(uiColor: .tertiarySystemGroupedBackground),
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                )

            HStack(spacing: 10) {
                Button("Defer") {
                    Task {
                        do {
                            try await model.answerDecision(decisionId: decision.decisionId, optionId: nil, note: decisionNote, deferChoice: true)
                            decisionNote = ""
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                }
                .buttonStyle(CapsuleButtonStyle(fill: Color(uiColor: .tertiarySystemFill), foreground: .primary, height: 44))
                .frame(maxWidth: 112)

                Button("Confirm Choice") {
                    Task {
                        do {
                            try await model.answerDecision(decisionId: decision.decisionId, optionId: picked, note: decisionNote, deferChoice: false)
                            decisionNote = ""
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                }
                .buttonStyle(CapsuleButtonStyle(fill: .accentColor, foreground: .white, height: 44))
            }
        }
        .padding(16)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    // MARK: - State 2: L1 Artifact Canvas & Spatial Pinning

    @ViewBuilder
    private var l1ArtifactCanvas: some View {
        if let session = activeSession {
            let pins = model.pins(for: session.sessionId)
            let queuedCount = pins.filter { $0.status == .queued }.count

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    l1SessionHeader(session, pinCount: pins.count)

                    // Tappable changed/workspace file chips so users don't have to type paths manually.
                    if !fileTargets.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(fileTargets.first?.isChanged == true ? "Changed Files" : "Workspace Files")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .textCase(.uppercase)
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(fileTargets) { file in
                                        let active = pinPath == file.path
                                        Button {
                                            pinPath = file.path
                                        } label: {
                                            HStack(spacing: 6) {
                                                Text(file.shortName)
                                                    .font(.caption.monospaced().weight(active ? .semibold : .regular))
                                                if file.isChanged {
                                                    Text("+\(file.added) −\(file.removed)")
                                                        .font(.caption2.monospaced())
                                                        .foregroundStyle(active ? .white.opacity(0.85) : .secondary)
                                                }
                                            }
                                            .padding(.horizontal, 12)
                                            .padding(.vertical, 7)
                                            .background(active ? Color.accentColor : Palette.cell, in: Capsule())
                                            .foregroundStyle(active ? .white : .primary)
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }
                        }
                    } else if loadingFiles {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text("Loading session files…")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                    }

                    if pins.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("No review pins queued")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.primary)
                            Text("Pick a file above or enter a path below to queue directives. Pins sync with your desktop and apply in one pass.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        .padding(16)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    } else {
                        VStack(spacing: 10) {
                            ForEach(Array(pins.enumerated()), id: \.element.id) { idx, pin in
                                pinCard(pin, index: idx + 1, sessionId: session.sessionId)
                            }
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 16)
            }
            .scrollDismissesKeyboard(.interactively)
            .safeAreaInset(edge: .bottom) {
                pinComposerDock(session: session, queuedCount: queuedCount)
            }
        } else {
            ContentUnavailableView {
                Label("No Session Selected", systemImage: "square.stack.3d.up")
            } description: {
                Text("Start or select a session to attach spatial review pins.")
            }
        }
    }

    private func l1SessionHeader(_ session: SessionInfo, pinCount: Int) -> some View {
        HStack(spacing: 10) {
            AgentBadge(agent: session.agent, size: 30)
            Menu {
                ForEach(liveSessions) { s in
                    Button {
                        selectedSessionId = s.sessionId
                    } label: {
                        if s.sessionId == session.sessionId {
                            Label(model.sessionTitle(s), systemImage: "checkmark")
                        } else {
                            Text(model.sessionTitle(s))
                        }
                    }
                }
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 4) {
                        Text(model.sessionTitle(session))
                            .font(.headline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Image(systemName: "chevron.up.chevron.down")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                    }
                    Text(l1SessionSubtitle(session, pinCount: pinCount))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            .buttonStyle(.plain)
            Spacer(minLength: 8)
            Button {
                altitude = .l2Trace
            } label: {
                Text("L2 Trace")
                    .font(.caption.weight(.semibold))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(Color.purple.opacity(0.16), in: Capsule())
                    .foregroundStyle(.purple)
            }
            .buttonStyle(.plain)
        }
        .padding(14)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func l1SessionSubtitle(_ session: SessionInfo, pinCount: Int) -> String {
        var bits = [model.agentLabel(session)]
        if let branch = activeBranch, !branch.isEmpty {
            bits.append(branch)
        }
        bits.append("\(pinCount) pin\(pinCount == 1 ? "" : "s")")
        return bits.joined(separator: " · ")
    }

    private func pinCard(_ pin: ReviewPinModel, index: Int, sessionId: String) -> some View {
        let accent: Color = pin.status == .applied ? Palette.green : (pin.status == .applying ? .purple : Color.accentColor)
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text("\(index)")
                    .font(.caption2.weight(.bold))
                    .frame(width: 22, height: 22)
                    .background(accent.opacity(0.18), in: Circle())
                    .foregroundStyle(accent)
                Text(pin.locationLabel)
                    .font(.caption.monospaced())
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Spacer(minLength: 6)
                Text(pin.status.rawValue.capitalized)
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(accent.opacity(0.14), in: Capsule())
                    .foregroundStyle(accent)
                if pin.status == .queued {
                    Button {
                        Task { await model.removeReviewPin(sessionId: sessionId, pinId: pin.pinId) }
                    } label: {
                        Image(systemName: "xmark")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 24, height: 24)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Remove pin")
                }
            }
            if let snippet = pin.snippet, !snippet.isEmpty {
                Text(snippet)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(uiColor: .tertiarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
            Text(pin.note)
                .font(.subheadline)
                .foregroundStyle(.primary)
        }
        .padding(14)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func pinComposerDock(session: SessionInfo, queuedCount: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            // Quick-directive pills
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(quickDirectives, id: \.self) { chip in
                        Button(chip) {
                            pinNote = pinNote.isEmpty ? chip : "\(pinNote) · \(chip)"
                        }
                        .font(.caption.weight(.medium))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 7)
                        .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
                        .foregroundStyle(.primary)
                        .buttonStyle(.plain)
                    }
                }
            }

            // Unified grouped input card (replaces mismatched `.roundedBorder` boxes)
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    TextField("File path (e.g. EventStore.swift)", text: $pinPath)
                        .font(.subheadline.monospaced())
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 11)

                    Divider()
                        .frame(height: 22)

                    TextField("Lines", text: $pinLines)
                        .font(.subheadline.monospaced())
                        .keyboardType(.numbersAndPunctuation)
                        .autocorrectionDisabled()
                        .padding(.horizontal, 10)
                        .padding(.vertical, 11)
                        .frame(width: 82)
                }

                Divider()
                    .padding(.leading, 12)

                TextField("Directive or voice dictation…", text: $pinNote, axis: .vertical)
                    .font(.subheadline)
                    .lineLimit(1...3)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 11)
            }
            .background(
                Color(uiColor: .tertiarySystemGroupedBackground),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )

            // Matching capsule action buttons (same height & pill radius as ApprovalView)
            HStack(spacing: 10) {
                Button("Add Pin") {
                    let (s, e) = parseLines(pinLines)
                    Task {
                        do {
                            try await model.addReviewPin(
                                sessionId: session.sessionId,
                                path: pinPath,
                                startLine: s,
                                endLine: e,
                                note: pinNote
                            )
                            pinLines = ""
                            pinNote = ""
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                }
                .buttonStyle(CapsuleButtonStyle(fill: Color(uiColor: .tertiarySystemFill), foreground: .primary, height: 44))
                .frame(maxWidth: 118)
                .disabled(!canAddPin)

                Button("Apply \(queuedCount) Pin\(queuedCount == 1 ? "" : "s")") {
                    Task {
                        do {
                            try await model.applyReviewPins(sessionId: session.sessionId)
                            altitude = .l2Trace
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                }
                .buttonStyle(CapsuleButtonStyle(fill: .accentColor, foreground: .white, height: 44))
                .disabled(queuedCount == 0)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 12)
        .padding(.bottom, 10)
        .background(.bar)
        .overlay(alignment: .top) {
            Divider()
        }
    }

    // MARK: - State 3: L1→L2 Live Pin Execution + Full Trace

    @ViewBuilder
    private var l2LiveTrace: some View {
        if let session = activeSession {
            let pins = model.pins(for: session.sessionId)
            VStack(spacing: 0) {
                if !pins.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(Array(pins.prefix(4).enumerated()), id: \.element.id) { idx, pin in
                                let color: Color = pin.status == .applied ? Palette.green : (pin.status == .applying ? Color.accentColor : .secondary)
                                HStack(spacing: 6) {
                                    Image(systemName: pin.status == .applied ? "checkmark.circle.fill" : (pin.status == .applying ? "bolt.circle.fill" : "circle"))
                                        .font(.caption)
                                        .foregroundStyle(color)
                                    Text("Pin \(idx + 1) · \(pin.note)")
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(.primary)
                                        .lineLimit(1)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(Palette.cell, in: Capsule())
                                .frame(maxWidth: 220)
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.bottom, 8)
                    }
                }

                HStack {
                    Text("L2 · Live Trace")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.purple)
                    Spacer()
                    Button("Back to L1") {
                        altitude = .l1Canvas
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.purple)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .background(.bar)
                .overlay(alignment: .top) { Divider() }
                .overlay(alignment: .bottom) { Divider() }

                SessionView(sessionId: session.sessionId)
            }
        } else {
            ContentUnavailableView {
                Label("No Session Selected", systemImage: "text.bubble")
            } description: {
                Text("Select a session to inspect its live trace.")
            }
        }
    }

    private func parseLines(_ raw: String) -> (UInt32, UInt32) {
        let trimmed = raw.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return (0, 0) }
        let parts = trimmed.split(whereSeparator: { $0 == "-" || $0 == "–" || $0 == ":" })
        if parts.count >= 2, let a = UInt32(parts[0].trimmingCharacters(in: .whitespaces)),
           let b = UInt32(parts[1].trimmingCharacters(in: .whitespaces)) {
            return (a, max(a, b))
        }
        if let n = UInt32(trimmed) { return (n, n) }
        return (0, 0)
    }
}
