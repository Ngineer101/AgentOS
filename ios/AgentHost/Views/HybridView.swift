import SwiftUI

/// Unified Hybrid Workspace for iPhone: Semantic Zoom (`L0 Decisions` · `L1 Canvas` ·
/// `L2 Trace`) over AgentOS's real sessions, host approvals, untrusted agent forks,
/// and host-synced spatial review pins.
///
/// Security invariants:
/// - Host security approvals (`PendingApprovalModel`) NEVER allow swipe-to-approve:
///   they require explicit tap confirmation, show host-verified parameters, and block
///   `desktop_only` proposals with a clear "Approve on local desktop" notice.
/// - Agent choices (`AgentDecisionModel`) are visibly distinct (blue untrusted choice)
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

    private let quickDirectives = ["Append delta", "Add test", "Simplify", "Revert"]

    private var activeSession: SessionInfo? {
        if let id = selectedSessionId, let found = model.session(id) {
            return found
        }
        return model.sessions.first { !$0.isArchived }
    }

    private var blockingCount: Int {
        model.approvals.count + model.pendingDecisions.count
    }

    var body: some View {
        VStack(spacing: 0) {
            altitudeHeader
            switch altitude {
            case .l0Decisions:
                l0DecisionStack
            case .l1Canvas:
                l1ArtifactCanvas
            case .l2Trace:
                l2LiveTrace
            }
        }
        .background(Color.black.ignoresSafeArea())
        .navigationTitle("Hybrid")
        .navigationBarTitleDisplayMode(.inline)
        .task {
            await model.refreshDecisions()
            if let sid = activeSession?.sessionId {
                selectedSessionId = sid
                await model.loadReviewPins(sessionId: sid)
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

    // MARK: - Altitude Switcher

    private var altitudeHeader: some View {
        HStack(spacing: 6) {
            ForEach(MobileHybridAltitude.allCases) { alt in
                let active = altitude == alt
                Button {
                    withAnimation(.spring(response: 0.25, dampingFraction: 0.85)) {
                        altitude = alt
                    }
                    if let sid = activeSession?.sessionId, alt == .l1Canvas {
                        Task { await model.loadReviewPins(sessionId: sid) }
                    }
                } label: {
                    HStack(spacing: 5) {
                        Text(alt.rawValue)
                            .font(.caption.monospaced().weight(.bold))
                        Text(alt == .l0Decisions ? "Decisions" : (alt == .l1Canvas ? "Canvas" : "Trace"))
                            .font(.caption.weight(active ? .semibold : .regular))
                        if alt == .l0Decisions && blockingCount > 0 {
                            Text("\(blockingCount)")
                                .font(.caption2.weight(.bold))
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(active ? Color.black.opacity(0.25) : Color.blue.opacity(0.22))
                                .clipShape(Capsule())
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 7)
                    .background(
                        active
                            ? (alt == .l2Trace ? Color.purple : Color.blue)
                            : Color.clear
                    )
                    .foregroundStyle(active ? .white : (alt == .l2Trace ? Color.purple.opacity(0.9) : .secondary))
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
            }
        }
        .padding(3)
        .background(Color(white: 0.10))
        .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
    }

    // MARK: - State 1: L0 Ambient Ring Strip + Decision Stack

    private var l0DecisionStack: some View {
        ScrollView {
            VStack(spacing: 14) {
                ambientRingStrip

                if model.approvals.isEmpty && model.pendingDecisions.isEmpty {
                    VStack(spacing: 10) {
                        Image(systemName: "checkmark.circle.fill")
                            .font(.system(size: 32))
                            .foregroundStyle(.green)
                        Text("Decision Stack Clear")
                            .font(.headline)
                        Text("No host approvals or agent forks need your input right now.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                        if activeSession != nil {
                            Button("Inspect Artifact in L1") {
                                altitude = .l1Canvas
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(28)
                    .background(Color(white: 0.09))
                    .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
                } else {
                    // Host security approvals first: amber, tap-only confirmation.
                    ForEach(model.approvals) { approval in
                        hostApprovalCard(approval)
                    }
                    // Untrusted agent choices: blue, clearly separated from host approvals.
                    ForEach(model.pendingDecisions) { decision in
                        agentForkCard(decision)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 24)
        }
    }

    private var ambientRingStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 10) {
                ForEach(model.sessions.filter { !$0.isArchived }.prefix(8)) { s in
                    let isSelected = activeSession?.sessionId == s.sessionId
                    let hasApproval = model.approvals.contains { $0.sessionId == s.sessionId }
                    let hasFork = model.pendingDecisions.contains { $0.sessionId == s.sessionId }
                    let color: Color = hasApproval ? Palette.orange : (hasFork ? Color.blue : (SessionStateName.isBusy(s.state) ? .green : .secondary))
                    Button {
                        selectedSessionId = s.sessionId
                        altitude = .l1Canvas
                        Task { await model.loadReviewPins(sessionId: s.sessionId) }
                    } label: {
                        VStack(spacing: 5) {
                            ZStack {
                                Circle()
                                    .stroke(color.opacity(0.25), lineWidth: 3)
                                    .frame(width: 34, height: 34)
                                Circle()
                                    .trim(from: 0, to: SessionStateName.isBusy(s.state) ? 0.65 : 1.0)
                                    .stroke(color, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                                    .rotationEffect(.degrees(-90))
                                    .frame(width: 34, height: 34)
                                Circle()
                                    .fill(color)
                                    .frame(width: 8, height: 8)
                            }
                            Text(s.title?.isEmpty == false ? s.title! : model.agentLabel(s))
                                .font(.caption2.weight(isSelected ? .semibold : .regular))
                                .lineLimit(1)
                                .frame(width: 72)
                        }
                        .padding(.vertical, 8)
                        .padding(.horizontal, 6)
                        .background(isSelected ? Color.blue.opacity(0.16) : Color(white: 0.09))
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(isSelected ? Color.blue.opacity(0.55) : Color.white.opacity(0.08), lineWidth: 1)
                        )
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func hostApprovalCard(_ approval: PendingApprovalModel) -> some View {
        let desktopOnly = approval.arguments["desktop_only"].bool == true
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("HOST APPROVAL · VERIFIED", systemImage: "shield.lefthalf.filled")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(Palette.orange)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(Palette.orange.opacity(0.16))
                    .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
                Spacer()
                Text(approval.tool)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            }

            Text(approval.summary ?? approval.tool)
                .font(.headline)
                .foregroundStyle(.white)

            Text("Tap-only security boundary. Swipe is disabled for host credentialed actions.")
                .font(.caption)
                .foregroundStyle(Palette.orange.opacity(0.9))

            if desktopOnly {
                HStack(spacing: 8) {
                    Image(systemName: "desktopcomputer")
                    Text("Approve on local desktop")
                        .font(.subheadline.weight(.semibold))
                }
                .foregroundStyle(Palette.orange)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 10)
                .background(Palette.orange.opacity(0.14))
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }

            HStack(spacing: 10) {
                Button(role: .destructive) {
                    Task {
                        do {
                            try await model.respond(approval.approvalId, approve: false)
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                } label: {
                    Text("Deny")
                        .font(.subheadline.weight(.semibold))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 11)
                        .background(Color.red.opacity(0.16))
                        .foregroundStyle(.red)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .buttonStyle(.plain)

                if !desktopOnly {
                    Button {
                        Task {
                            do {
                                try await model.respond(approval.approvalId, approve: true)
                            } catch {
                                actionError = error.localizedDescription
                            }
                        }
                    } label: {
                        Text("Approve Once")
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 11)
                            .background(Color.green)
                            .foregroundStyle(.black)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(16)
        .background(Color(white: 0.11))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(Palette.orange.opacity(0.38), lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private func agentForkCard(_ decision: AgentDecisionModel) -> some View {
        let picked = selectedOptionByDecision[decision.decisionId]
            ?? decision.options.first(where: { $0.recommended == true })?.id
            ?? decision.options.first?.id

        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("AGENT FORK · CHOICE")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(Color.blue)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(Color.blue.opacity(0.18))
                    .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
                Spacer()
                Button("Zoom L1 ›") {
                    selectedSessionId = decision.sessionId
                    altitude = .l1Canvas
                    Task { await model.loadReviewPins(sessionId: decision.sessionId) }
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(Color.blue)
            }

            Text(decision.title)
                .font(.headline)
                .foregroundStyle(.white)
            Text(decision.summary)
                .font(.subheadline)
                .foregroundStyle(.secondary)

            VStack(spacing: 8) {
                ForEach(decision.options) { opt in
                    let selected = picked == opt.id
                    Button {
                        selectedOptionByDecision[decision.decisionId] = opt.id
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(opt.label)
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(.white)
                                Spacer()
                                if opt.recommended == true {
                                    Text("Rec")
                                        .font(.caption2.weight(.bold))
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(Color.green.opacity(0.2))
                                        .foregroundStyle(.green)
                                        .clipShape(Capsule())
                                }
                            }
                            if let summary = opt.summary, !summary.isEmpty {
                                Text(summary)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(selected ? Color.blue.opacity(0.16) : Color.white.opacity(0.05))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(selected ? Color.blue : Color.white.opacity(0.09), lineWidth: selected ? 1.5 : 0.5)
                        )
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }

            TextField("Optional steering note…", text: $decisionNote)
                .textFieldStyle(.roundedBorder)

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
                .buttonStyle(.bordered)

                Button {
                    Task {
                        do {
                            try await model.answerDecision(decisionId: decision.decisionId, optionId: picked, note: decisionNote, deferChoice: false)
                            decisionNote = ""
                        } catch {
                            actionError = error.localizedDescription
                        }
                    }
                } label: {
                    Text("Confirm Choice")
                        .font(.subheadline.weight(.semibold))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 10)
                        .background(Color.blue)
                        .foregroundStyle(.white)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .buttonStyle(.plain)
            }
        }
        .padding(16)
        .background(Color(white: 0.11))
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(Color.blue.opacity(0.38), lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    // MARK: - State 2: L1 Artifact Canvas & Spatial Pinning

    private var l1ArtifactCanvas: some View {
        guard let session = activeSession else {
            return AnyView(
                Text("Start or select a session to pin spatial review notes.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            )
        }
        let pins = model.pins(for: session.sessionId)
        let queuedCount = pins.filter { $0.status == .queued }.count

        return AnyView(
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(session.title ?? model.agentLabel(session))
                                    .font(.headline)
                                Text("\(model.agentLabel(session)) · \(pins.count) spatial pins")
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("L2 Trace ▲") {
                                altitude = .l2Trace
                            }
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.purple)
                        }

                        if pins.isEmpty {
                            Text("Drop spatial review pins below — they sync with your desktop and apply in one structured batch.")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .padding(14)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(Color(white: 0.09))
                                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        } else {
                            ForEach(Array(pins.enumerated()), id: \.element.id) { idx, pin in
                                let accent: Color = pin.status == .applied ? .green : (pin.status == .applying ? .purple : Color.blue)
                                VStack(alignment: .leading, spacing: 6) {
                                    HStack {
                                        Text("\(idx + 1)")
                                            .font(.caption2.weight(.bold))
                                            .frame(width: 20, height: 20)
                                            .background(accent)
                                            .foregroundStyle(.white)
                                            .clipShape(Circle())
                                        Text(pin.locationLabel)
                                            .font(.caption.monospaced())
                                            .foregroundStyle(accent)
                                            .lineLimit(1)
                                        Spacer()
                                        Text(pin.status.rawValue.capitalized)
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(accent)
                                        if pin.status == .queued {
                                            Button {
                                                Task { await model.removeReviewPin(sessionId: session.sessionId, pinId: pin.pinId) }
                                            } label: {
                                                Image(systemName: "xmark")
                                                    .font(.caption2)
                                                    .foregroundStyle(.secondary)
                                            }
                                            .buttonStyle(.plain)
                                        }
                                    }
                                    Text(pin.note)
                                        .font(.subheadline)
                                        .foregroundStyle(.white)
                                }
                                .padding(12)
                                .background(accent.opacity(0.10))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                                        .strokeBorder(accent.opacity(0.42), lineWidth: 1)
                                )
                                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                            }
                        }
                    }
                    .padding(16)
                }

                // Bottom Floating Pin Sheet
                VStack(alignment: .leading, spacing: 10) {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(quickDirectives, id: \.self) { chip in
                                Button(chip) {
                                    pinNote = pinNote.isEmpty ? chip : "\(pinNote) · \(chip)"
                                }
                                .font(.caption.weight(.medium))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(Color.white.opacity(0.10))
                                .foregroundStyle(.white)
                                .clipShape(Capsule())
                            }
                        }
                    }

                    HStack(spacing: 8) {
                        TextField("File path (e.g. EventStore.swift)", text: $pinPath)
                            .textFieldStyle(.roundedBorder)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField("Lines", text: $pinLines)
                            .textFieldStyle(.roundedBorder)
                            .frame(width: 78)
                    }

                    TextField("Directive or voice dictation…", text: $pinNote)
                        .textFieldStyle(.roundedBorder)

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
                        .buttonStyle(.bordered)

                        Button {
                            Task {
                                do {
                                    try await model.applyReviewPins(sessionId: session.sessionId)
                                    altitude = .l2Trace
                                } catch {
                                    actionError = error.localizedDescription
                                }
                            }
                        } label: {
                            Text("Apply \(queuedCount) Pin\(queuedCount == 1 ? "" : "s")")
                                .font(.subheadline.weight(.semibold))
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 10)
                                .background(queuedCount > 0 ? Color.blue : Color.white.opacity(0.12))
                                .foregroundStyle(.white)
                                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .disabled(queuedCount == 0)
                    }
                }
                .padding(16)
                .background(Color(white: 0.11))
                .overlay(Rectangle().frame(height: 0.5).foregroundStyle(Color.white.opacity(0.14)), alignment: .top)
            }
        )
    }

    // MARK: - State 3: L1→L2 Live Pin Execution + Full Trace

    private var l2LiveTrace: some View {
        guard let session = activeSession else {
            return AnyView(
                Text("Select a session to inspect its L2 live trace.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            )
        }
        let pins = model.pins(for: session.sessionId)
        return AnyView(
            VStack(spacing: 0) {
                if !pins.isEmpty {
                    VStack(spacing: 6) {
                        ForEach(Array(pins.prefix(3).enumerated()), id: \.element.id) { idx, pin in
                            let color: Color = pin.status == .applied ? .green : (pin.status == .applying ? Color.blue : .secondary)
                            HStack(spacing: 8) {
                                Image(systemName: pin.status == .applied ? "checkmark.circle.fill" : (pin.status == .applying ? "bolt.circle.fill" : "circle"))
                                    .foregroundStyle(color)
                                Text("Pin \(idx + 1) · \(pin.note)")
                                    .font(.caption.weight(.medium))
                                    .lineLimit(1)
                                Spacer()
                                Text(pin.status.rawValue.capitalized)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(color)
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 7)
                            .background(color.opacity(0.12))
                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 8)
                }

                // Purple-accented L2 Raw Trace header + live session stream
                HStack {
                    Text("L2 · LIVE ACP TRACE")
                        .font(.caption2.monospaced().weight(.bold))
                        .foregroundStyle(.purple)
                    Spacer()
                    Button("Back to L1 ▾") {
                        altitude = .l1Canvas
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.purple)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .background(Color(white: 0.08))
                .overlay(Rectangle().frame(height: 1).foregroundStyle(Color.purple.opacity(0.45)), alignment: .top)

                SessionView(sessionId: session.sessionId)
            }
        )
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
