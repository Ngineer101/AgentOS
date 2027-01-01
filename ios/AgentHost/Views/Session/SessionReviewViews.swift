import SwiftUI

// MARK: - Inline Agent Choice Card (shown right inside SessionView transcript)

/// Native card for structured choices surfaced by `agenthost__ask_decision`.
/// Supports single-select, multi-select, custom "Other…" text, multi-question
/// batches (1–4 sub-questions), `impact` tags, and tappable `files` chips.
/// Clearly separated from host security approvals: accent tint, zero host privileges.
struct SessionDecisionCard: View {
    @EnvironmentObject private var model: AppModel
    let decision: AgentDecisionModel
    var onError: (String) -> Void

    @State private var singlePicks: [String: String] = [:]
    @State private var multiPicks: [String: Set<String>] = [:]
    @State private var otherActive: Set<String> = []
    @State private var otherText: [String: String] = [:]
    @State private var note = ""
    @State private var sending = false
    @State private var selectionTicks = 0
    @State private var copiedFile: String?

    private var questions: [DecisionQuestionModel] {
        decision.questions ?? []
    }

    private var isMultiQuestion: Bool {
        !questions.isEmpty
    }

    private func defaultSinglePick(for options: [DecisionOptionModel]) -> String? {
        options.first(where: { $0.recommended == true })?.id ?? options.first?.id
    }

    private func selectedIds(stateKey: String, options: [DecisionOptionModel], multiSelect: Bool, allowOther: Bool) -> Set<String> {
        if multiSelect {
            if let existing = multiPicks[stateKey] {
                return existing
            }
            if allowOther && otherActive.contains(stateKey) {
                return []
            }
            let rec = Set(options.filter { $0.recommended == true }.map(\.id))
            if !rec.isEmpty { return rec }
            if let first = options.first?.id { return [first] }
            return []
        } else {
            if allowOther && otherActive.contains(stateKey) {
                return []
            }
            if let picked = singlePicks[stateKey] {
                return [picked]
            }
            if let def = defaultSinglePick(for: options) {
                return [def]
            }
            return []
        }
    }

    private func toggleOption(stateKey: String, optionId: String, options: [DecisionOptionModel], multiSelect: Bool, allowOther: Bool) {
        selectionTicks += 1
        if multiSelect {
            var current = selectedIds(stateKey: stateKey, options: options, multiSelect: true, allowOther: allowOther)
            if current.contains(optionId) {
                current.remove(optionId)
            } else {
                current.insert(optionId)
            }
            multiPicks[stateKey] = current
        } else {
            otherActive.remove(stateKey)
            singlePicks[stateKey] = optionId
        }
    }

    private func toggleOther(stateKey: String, multiSelect: Bool) {
        selectionTicks += 1
        if otherActive.contains(stateKey) {
            otherActive.remove(stateKey)
        } else {
            otherActive.insert(stateKey)
            if !multiSelect {
                singlePicks.removeValue(forKey: stateKey)
            }
        }
    }

    private var confirmLabel: String {
        if isMultiQuestion { return "Send Answers" }
        if decision.multiSelect == true { return "Confirm Selection" }
        return "Confirm Choice"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Label("Agent choice", systemImage: "questionmark.circle.fill")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Color.accentColor.opacity(0.15), in: Capsule())
                Spacer(minLength: 8)
                Text("No host privilege")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(decision.title)
                    .font(.headline)
                    .foregroundStyle(.primary)
                if !decision.summary.isEmpty {
                    Text(decision.summary)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }

            if isMultiQuestion {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(Array(questions.enumerated()), id: \.element.id) { idx, q in
                        let sk = "\(decision.decisionId)::\(q.id)"
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 6) {
                                Text("\(idx + 1). \(q.prompt)")
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(.primary)
                                Spacer(minLength: 4)
                                if q.multiSelect == true {
                                    Text("Select any")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                            }
                            optionsList(
                                stateKey: sk,
                                options: q.options,
                                multiSelect: q.multiSelect == true,
                                allowOther: q.allowOther == true
                            )
                        }
                        if idx + 1 < questions.count {
                            Divider()
                        }
                    }
                }
            } else {
                if decision.multiSelect == true {
                    Text("Select one or more options")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                optionsList(
                    stateKey: decision.decisionId,
                    options: decision.options,
                    multiSelect: decision.multiSelect == true,
                    allowOther: decision.allowOther == true
                )
            }

            TextField("Optional note…", text: $note, axis: .vertical)
                .font(.subheadline)
                .lineLimit(1...3)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(
                    Color(uiColor: .tertiarySystemGroupedBackground),
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                )

            HStack(spacing: 10) {
                Button("Defer") {
                    submit(deferChoice: true)
                }
                .buttonStyle(CapsuleButtonStyle(fill: Color(uiColor: .tertiarySystemFill), foreground: .primary, height: 44))
                .frame(maxWidth: 108)
                .disabled(sending)

                Button(confirmLabel) {
                    submit(deferChoice: false)
                }
                .buttonStyle(CapsuleButtonStyle(fill: .accentColor, foreground: .white, height: 44))
                .disabled(sending)
            }
        }
        .padding(16)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.accentColor.opacity(0.32), lineWidth: 1)
        )
        .sensoryFeedback(.selection, trigger: selectionTicks)
    }

    @ViewBuilder
    private func optionsList(
        stateKey: String,
        options: [DecisionOptionModel],
        multiSelect: Bool,
        allowOther: Bool
    ) -> some View {
        let picked = selectedIds(stateKey: stateKey, options: options, multiSelect: multiSelect, allowOther: allowOther)
        VStack(spacing: 8) {
            ForEach(options) { opt in
                let isSelected = picked.contains(opt.id)
                let iconName: String = {
                    if multiSelect {
                        return isSelected ? "checkmark.square.fill" : "square"
                    }
                    return isSelected ? "checkmark.circle.fill" : "circle"
                }()
                VStack(alignment: .leading, spacing: 6) {
                    Button {
                        withAnimation(.snappy(duration: 0.18)) {
                            toggleOption(stateKey: stateKey, optionId: opt.id, options: options, multiSelect: multiSelect, allowOther: allowOther)
                        }
                    } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: iconName)
                                .font(.body)
                                .foregroundStyle(isSelected ? Color.accentColor : .secondary)
                                .padding(.top, 1)
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(opt.label)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(.primary)
                                        .multilineTextAlignment(.leading)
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
                                        .multilineTextAlignment(.leading)
                                }
                            }
                            Spacer(minLength: 0)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)

                    let impacts = opt.impact ?? []
                    let files = opt.files ?? []
                    if !impacts.isEmpty || !files.isEmpty {
                        ChipFlowLayout(spacing: 6) {
                            ForEach(Array(impacts.prefix(4).enumerated()), id: \.offset) { _, tag in
                                Text(tag)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
                            }
                            ForEach(Array(files.prefix(4).enumerated()), id: \.offset) { _, path in
                                let short = (path as NSString).lastPathComponent
                                Button {
                                    UIPasteboard.general.string = path
                                    copiedFile = path
                                    DispatchQueue.main.asyncAfter(deadline: .now() + 1.4) {
                                        if copiedFile == path { copiedFile = nil }
                                    }
                                } label: {
                                    HStack(spacing: 4) {
                                        Image(systemName: copiedFile == path ? "checkmark" : "doc.text")
                                            .font(.caption2)
                                        Text(short)
                                            .font(.caption2.monospaced())
                                            .lineLimit(1)
                                    }
                                    .foregroundStyle(Color.accentColor)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(Color.accentColor.opacity(0.12), in: Capsule())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Copy path \(path)")
                            }
                        }
                        .padding(.leading, 28)
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    isSelected ? Color.accentColor.opacity(0.12) : Color(uiColor: .tertiarySystemGroupedBackground),
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(isSelected ? Color.accentColor : Color.clear, lineWidth: 1.5)
                )
            }

            if allowOther {
                let isOther = otherActive.contains(stateKey)
                let otherBinding = Binding<String>(
                    get: { otherText[stateKey] ?? "" },
                    set: { otherText[stateKey] = $0 }
                )
                VStack(alignment: .leading, spacing: 8) {
                    Button {
                        withAnimation(.snappy(duration: 0.18)) {
                            toggleOther(stateKey: stateKey, multiSelect: multiSelect)
                        }
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: multiSelect
                                ? (isOther ? "checkmark.square.fill" : "square")
                                : (isOther ? "checkmark.circle.fill" : "circle"))
                                .font(.body)
                                .foregroundStyle(isOther ? Color.accentColor : .secondary)
                            Text("Other…")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.primary)
                            Spacer(minLength: 0)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)

                    if isOther {
                        TextField("Write your own answer…", text: otherBinding, axis: .vertical)
                            .font(.subheadline)
                            .lineLimit(1...3)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 8)
                            .background(Palette.cell, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    isOther ? Color.accentColor.opacity(0.12) : Color(uiColor: .tertiarySystemGroupedBackground),
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(isOther ? Color.accentColor : Color.clear, lineWidth: 1.5)
                )
            }
        }
    }

    private func submit(deferChoice: Bool) {
        sending = true
        let trimmedNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        var optionId: String? = nil
        var optionIds: [String]? = nil
        var answers: [DecisionQuestionAnswerModel]? = nil
        var finalNote: String? = trimmedNote.isEmpty ? nil : trimmedNote

        if !deferChoice {
            if isMultiQuestion {
                answers = questions.map { q in
                    let sk = "\(decision.decisionId)::\(q.id)"
                    let ids = Array(selectedIds(
                        stateKey: sk,
                        options: q.options,
                        multiSelect: q.multiSelect == true,
                        allowOther: q.allowOther == true
                    )).sorted()
                    let otherVal: String? = otherActive.contains(sk)
                        ? otherText[sk]?.trimmingCharacters(in: .whitespacesAndNewlines)
                        : nil
                    return DecisionQuestionAnswerModel(
                        questionId: q.id,
                        optionIds: ids,
                        other: (otherVal?.isEmpty == false) ? otherVal : nil
                    )
                }
            } else {
                let ids = Array(selectedIds(
                    stateKey: decision.decisionId,
                    options: decision.options,
                    multiSelect: decision.multiSelect == true,
                    allowOther: decision.allowOther == true
                )).sorted()
                if decision.multiSelect == true {
                    optionIds = ids
                } else {
                    optionId = ids.first
                }
                if otherActive.contains(decision.decisionId),
                   let custom = otherText[decision.decisionId]?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !custom.isEmpty
                {
                    if let existing = finalNote {
                        finalNote = "\(custom)\n\(existing)"
                    } else {
                        finalNote = custom
                    }
                }
            }
        }

        Task {
            do {
                try await model.answerDecision(
                    decisionId: decision.decisionId,
                    optionId: optionId,
                    optionIds: optionIds,
                    answers: answers,
                    note: finalNote,
                    deferChoice: deferChoice
                )
                note = ""
                sending = false
            } catch {
                sending = false
                onError(userMessage(for: error))
            }
        }
    }
}

/// Compact historical card rendered in the transcript once a structured choice is answered.
struct ResolvedDecisionRow: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String
    let seq: Int64
    let title: String
    let labels: [String]
    let answers: [ResolvedDecisionAnswer]
    let note: String?
    let deferred: Bool
    let timedOut: Bool
    let withdrawn: Bool

    @State private var pinTaps = 0

    private var isMuted: Bool { deferred || timedOut || withdrawn }
    private var isPinned: Bool {
        model.findMessagePin(sessionId: sessionId, eventSeq: seq, blockAnchor: nil) != nil
    }
    private var canPin: Bool {
        model.hostSupportsMessagePins || model.isDemo
    }

    private var pinExcerpt: String {
        var lines: [String] = ["**\(title)**", ""]
        if withdrawn {
            lines.append("Withdrawn by the agent")
        } else if timedOut {
            lines.append("Timed out")
        } else if deferred {
            lines.append("Deferred")
        } else if !answers.isEmpty {
            for a in answers {
                var picks = a.labels
                if let other = a.other, !other.isEmpty { picks.append(other) }
                let val = picks.isEmpty ? "No selection" : picks.joined(separator: ", ")
                lines.append("- **\(a.prompt)**: \(val)")
            }
        } else if !labels.isEmpty {
            lines.append("Chosen: \(labels.joined(separator: ", "))")
        } else {
            lines.append("Answered")
        }
        if let note, !note.isEmpty {
            lines.append("Note: \(note)")
        }
        return lines.joined(separator: "\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: isMuted ? "clock" : "checkmark.circle.fill")
                    .font(.subheadline)
                    .foregroundStyle(isMuted ? Color.secondary : Palette.green)
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if canPin {
                    Button {
                        pinTaps += 1
                        Task {
                            await model.toggleMessagePin(
                                sessionId: sessionId,
                                eventSeq: seq,
                                blockAnchor: nil,
                                kind: .decision,
                                title: title,
                                excerpt: pinExcerpt
                            )
                        }
                    } label: {
                        Image(systemName: isPinned ? "pin.fill" : "pin")
                            .font(.caption)
                            .foregroundStyle(isPinned ? Color.accentColor : .secondary)
                            .frame(width: 28, height: 26)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isPinned ? "Unpin choice" : "Pin choice")
                }
            }

            if withdrawn {
                Text("Withdrawn by the agent")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else if timedOut {
                Text("Timed out without a response")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else if deferred {
                Text("Deferred")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else if !answers.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(answers.enumerated()), id: \.offset) { _, a in
                        let picks = a.labels + (a.other.flatMap { $0.isEmpty ? nil : [$0] } ?? [])
                        VStack(alignment: .leading, spacing: 2) {
                            Text(a.prompt)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Text(picks.isEmpty ? "No selection" : picks.joined(separator: ", "))
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(.primary)
                        }
                    }
                }
            } else {
                let shown = labels.isEmpty ? ["Answered"] : labels
                ChipFlowLayout(spacing: 6) {
                    ForEach(Array(shown.enumerated()), id: \.offset) { _, lbl in
                        Text(lbl)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(Palette.green)
                            .padding(.horizontal, 9)
                            .padding(.vertical, 4)
                            .background(Palette.green.opacity(0.15), in: Capsule())
                    }
                }
            }

            if let note, !note.isEmpty {
                Text("“\(note)”")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.white.opacity(0.08), lineWidth: 0.5)
        )
        .contextMenu {
            if canPin {
                Button {
                    Task {
                        await model.toggleMessagePin(
                            sessionId: sessionId,
                            eventSeq: seq,
                            blockAnchor: nil,
                            kind: .decision,
                            title: title,
                            excerpt: pinExcerpt
                        )
                    }
                } label: {
                    Label(isPinned ? "Unpin Choice" : "Pin Choice", systemImage: isPinned ? "pin.slash" : "pin")
                }
            }
            Button {
                UIPasteboard.general.string = pinExcerpt
            } label: {
                Label("Copy Choice", systemImage: "doc.on.doc")
            }
        }
        .sensoryFeedback(.impact(flexibility: .soft), trigger: pinTaps)
    }
}

// MARK: - PR-style Changes & Tap-a-Line Review Sheet

private enum ChangesTab: String, CaseIterable, Identifiable {
    case diff = "Diff"
    case files = "Files"

    var id: String { rawValue }
}

private struct LineCommentTarget: Identifiable {
    let id = UUID()
    let path: String
    let line: UInt32
    let snippet: String?

    var locationLabel: String {
        line > 0 ? "\(path):\(line)" : path
    }
}

/// Sheet opened from SessionView's toolbar to inspect git changes or browse
/// workspace files, tap any line to leave a PR-style review comment, and send
/// all queued comments to the agent in one batch.
struct SessionChangesSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let sessionId: String

    @State private var tab: ChangesTab = .diff
    @State private var changes: SessionChangesData?
    @State private var changesError: String?
    @State private var loadingChanges = false
    @State private var files: [String] = []
    @State private var filesError: String?
    @State private var loadingFiles = false
    @State private var fileFilter = ""
    @State private var collapsedFiles: Set<String> = []
    @State private var commentTarget: LineCommentTarget?
    @State private var sending = false
    @State private var actionError: String?

    private var session: SessionInfo? { model.session(sessionId) }
    private var hasWorktree: Bool { session?.worktree != nil }
    private var queuedPins: [ReviewPinModel] {
        model.pins(for: sessionId).filter { $0.status == .queued }
    }
    private var canReview: Bool {
        model.hostSupportsHybrid && (model.link.isOnline || model.isDemo)
    }

    private var filteredFiles: [String] {
        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return files }
        return files.filter { $0.localizedCaseInsensitiveContains(q) }
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if hasWorktree {
                    Picker("View", selection: $tab) {
                        ForEach(ChangesTab.allCases) { t in
                            Text(t.rawValue).tag(t)
                        }
                    }
                    .pickerStyle(.segmented)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                }

                Group {
                    if tab == .diff && hasWorktree {
                        diffContent
                    } else {
                        filesContent
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
            .navTitle(
                hasWorktree ? "Changes" : "Files",
                subtitle: changes?.branch ?? session?.shortBranch
            )
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        dismiss()
                    } label: {
                        ToolbarIcon(systemName: "xmark")
                    }
                    .accessibilityLabel("Close")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        Task { await refreshCurrent() }
                    } label: {
                        ToolbarIcon(systemName: "arrow.clockwise")
                    }
                    .accessibilityLabel("Refresh")
                }
            }
            .safeAreaInset(edge: .bottom) {
                if !queuedPins.isEmpty {
                    sendCommentsBar
                }
            }
            .sheet(item: $commentTarget) { target in
                ReviewCommentEditorSheet(sessionId: sessionId, target: target)
                    .environmentObject(model)
                    .presentationDetents([.medium])
            }
            .alert("Error", isPresented: Binding(
                get: { actionError != nil },
                set: { if !$0 { actionError = nil } }
            )) {
                Button("OK", role: .cancel) { actionError = nil }
            } message: {
                Text(actionError ?? "")
            }
            .task {
                tab = hasWorktree ? .diff : .files
                await model.loadReviewPins(sessionId: sessionId)
                await refreshCurrent()
            }
            .onChange(of: tab) { _, _ in
                Task { await refreshCurrent() }
            }
        }
    }

    private func refreshCurrent() async {
        if tab == .diff && hasWorktree {
            await loadChanges()
        } else {
            await loadFiles()
        }
    }

    private func loadChanges() async {
        loadingChanges = true
        changesError = nil
        do {
            changes = try await model.fetchSessionChanges(sessionId: sessionId)
        } catch {
            changesError = userMessage(for: error)
        }
        loadingChanges = false
    }

    private func loadFiles() async {
        loadingFiles = true
        filesError = nil
        do {
            files = try await model.fetchSessionFiles(sessionId: sessionId)
        } catch {
            filesError = userMessage(for: error)
        }
        loadingFiles = false
    }

    // MARK: - Diff View

    @ViewBuilder
    private var diffContent: some View {
        if loadingChanges && changes == nil {
            ProgressView("Loading changes…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let err = changesError {
            ContentUnavailableView("Couldn’t Load Changes", systemImage: "exclamationmark.triangle", description: Text(err))
        } else if let data = changes {
            if data.files.isEmpty {
                ContentUnavailableView {
                    Label("No Changes Yet", systemImage: "doc.text")
                } description: {
                    Text(data.against.map { "No changes on \(data.branch) against \($0)." } ?? "No changes on \(data.branch) yet.")
                } actions: {
                    Button("Browse Files") { tab = .files }
                        .buttonStyle(.bordered)
                        .buttonBorderShape(.capsule)
                }
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        diffSummaryRow(data)
                        if canReview {
                            Text("Tap any line to leave a review comment.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        ForEach(data.files) { file in
                            diffFileCard(file)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                }
            }
        }
    }

    private func diffSummaryRow(_ data: SessionChangesData) -> some View {
        let totalAdded = data.files.reduce(0) { $0 + $1.added }
        let totalRemoved = data.files.reduce(0) { $0 + $1.removed }
        return HStack(spacing: 8) {
            Text("\(data.files.count) file\(data.files.count == 1 ? "" : "s")")
                .font(.footnote.weight(.medium))
                .foregroundStyle(.secondary)
            Text("+\(totalAdded)")
                .font(.footnote.monospaced().weight(.semibold))
                .foregroundStyle(Palette.green)
            Text("−\(totalRemoved)")
                .font(.footnote.monospaced().weight(.semibold))
                .foregroundStyle(Palette.red)
            Spacer()
            if data.truncated {
                Text("Truncated")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Palette.orange)
            }
        }
    }

    private func diffFileCard(_ file: ParsedDiffFile) -> some View {
        let collapsed = collapsedFiles.contains(file.path)
        let filePins = model.pins(for: sessionId).filter { $0.path == file.path && $0.status != .applied }
        let fileLevelPins = filePins.filter { $0.startLine == 0 }

        return VStack(alignment: .leading, spacing: 0) {
            // File header
            HStack(spacing: 8) {
                Button {
                    if collapsed { collapsedFiles.remove(file.path) } else { collapsedFiles.insert(file.path) }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: collapsed ? "chevron.right" : "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 14)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(file.fileName)
                                .font(.subheadline.monospaced().weight(.semibold))
                                .foregroundStyle(.primary)
                                .lineLimit(1)
                            if !file.directory.isEmpty {
                                Text(file.directory)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                HStack(spacing: 5) {
                    if file.added > 0 {
                        Text("+\(file.added)")
                            .font(.caption2.monospaced().weight(.semibold))
                            .foregroundStyle(Palette.green)
                    }
                    if file.removed > 0 {
                        Text("−\(file.removed)")
                            .font(.caption2.monospaced().weight(.semibold))
                            .foregroundStyle(Palette.red)
                    }
                }

                if canReview {
                    Button {
                        commentTarget = LineCommentTarget(path: file.path, line: 0, snippet: nil)
                    } label: {
                        Image(systemName: "text.bubble")
                            .font(.footnote)
                            .foregroundStyle(Color.accentColor)
                            .frame(width: 30, height: 30)
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Comment on \(file.fileName)")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)

            if !collapsed {
                Divider()

                ForEach(fileLevelPins) { pin in
                    InlineReviewCommentRow(pin: pin) {
                        Task { await model.removeReviewPin(sessionId: sessionId, pinId: pin.pinId) }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                }

                ScrollView(.horizontal, showsIndicators: false) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(file.lines) { line in
                            diffLineRow(line, filePath: file.path, filePins: filePins)
                        }
                    }
                    .frame(minWidth: UIScreen.main.bounds.width - 32, alignment: .leading)
                }
            }
        }
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    @ViewBuilder
    private func diffLineRow(_ line: ParsedDiffLine, filePath: String, filePins: [ReviewPinModel]) -> some View {
        if line.kind == .hunk {
            Text(line.text)
                .font(.caption2.monospaced())
                .foregroundStyle(.secondary)
                .padding(.horizontal, 12)
                .padding(.vertical, 5)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(uiColor: .tertiarySystemGroupedBackground))
        } else {
            let lineNo = line.commentLine
            let anchored = lineNo > 0 ? filePins.filter { $0.startLine == lineNo } : []
            let bg: Color = {
                switch line.kind {
                case .added: return Palette.green.opacity(0.13)
                case .removed: return Palette.red.opacity(0.13)
                default: return .clear
                }
            }()
            let prefix: String = {
                switch line.kind {
                case .added: return "+"
                case .removed: return "−"
                default: return " "
                }
            }()
            let prefixColor: Color = {
                switch line.kind {
                case .added: return Palette.green
                case .removed: return Palette.red
                default: return .secondary
                }
            }()

            VStack(alignment: .leading, spacing: 0) {
                Button {
                    guard canReview else { return }
                    let trimmed = line.text.trimmingCharacters(in: .whitespaces)
                    commentTarget = LineCommentTarget(
                        path: filePath,
                        line: lineNo,
                        snippet: trimmed.isEmpty ? nil : trimmed
                    )
                } label: {
                    HStack(alignment: .top, spacing: 6) {
                        Text(lineNo > 0 ? "\(lineNo)" : "")
                            .font(.caption2.monospaced())
                            .foregroundStyle(anchored.isEmpty ? Color(uiColor: .tertiaryLabel) : Color.accentColor)
                            .frame(width: 34, alignment: .trailing)
                        Text(prefix)
                            .font(.caption.monospaced().weight(.semibold))
                            .foregroundStyle(prefixColor)
                            .frame(width: 10)
                        Text(line.text.isEmpty ? " " : line.text)
                            .font(.caption.monospaced())
                            .foregroundStyle(.primary)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(bg)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                ForEach(anchored) { pin in
                    InlineReviewCommentRow(pin: pin) {
                        Task { await model.removeReviewPin(sessionId: sessionId, pinId: pin.pinId) }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                }
            }
        }
    }

    // MARK: - Files Browser

    @ViewBuilder
    private var filesContent: some View {
        if loadingFiles && files.isEmpty {
            ProgressView("Loading files…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let err = filesError {
            ContentUnavailableView("Couldn’t List Files", systemImage: "exclamationmark.triangle", description: Text(err))
        } else if files.isEmpty {
            ContentUnavailableView("No Files", systemImage: "folder", description: Text("This folder is empty."))
        } else {
            List {
                ForEach(filteredFiles, id: \.self) { path in
                    let count = model.pins(for: sessionId).filter { $0.path == path && $0.status == .queued }.count
                    NavigationLink {
                        SessionFileDetailView(sessionId: sessionId, path: path)
                            .environmentObject(model)
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "doc.text")
                                .foregroundStyle(.secondary)
                            Text(path)
                                .font(.subheadline.monospaced())
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 6)
                            if count > 0 {
                                Text("\(count)")
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(Color.accentColor.opacity(0.18), in: Capsule())
                                    .foregroundStyle(Color.accentColor)
                            }
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .searchable(text: $fileFilter, placement: .navigationBarDrawer(displayMode: .always), prompt: "Filter files")
        }
    }

    // MARK: - Bottom Send Comments Bar

    private var sendCommentsBar: some View {
        HStack {
            Button(sending ? "Sending…" : "Send \(queuedPins.count) Comment\(queuedPins.count == 1 ? "" : "s")") {
                sending = true
                Task {
                    do {
                        try await model.applyReviewPins(sessionId: sessionId)
                        sending = false
                        dismiss()
                    } catch {
                        sending = false
                        actionError = userMessage(for: error)
                    }
                }
            }
            .buttonStyle(CapsuleButtonStyle(fill: .accentColor, foreground: .white, height: 48))
            .disabled(sending)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}

// MARK: - Numbered File Viewer (tap any line to comment)

private struct SessionFileDetailView: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String
    let path: String

    @State private var file: SessionFileContent?
    @State private var error: String?
    @State private var loading = true
    @State private var commentTarget: LineCommentTarget?

    private var canReview: Bool {
        model.hostSupportsHybrid && (model.link.isOnline || model.isDemo)
    }
    private var filePins: [ReviewPinModel] {
        model.pins(for: sessionId).filter { $0.path == path && $0.status != .applied }
    }

    var body: some View {
        Group {
            if loading {
                ProgressView("Loading file…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let error {
                ContentUnavailableView("Couldn’t Open File", systemImage: "exclamationmark.triangle", description: Text(error))
            } else if let file {
                if file.binary {
                    ContentUnavailableView("Binary File", systemImage: "doc.zipper", description: Text("\(file.size) bytes"))
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            if canReview {
                                Text("Tap any line to leave a review comment.")
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 16)
                                    .padding(.vertical, 10)
                            }
                            ScrollView(.horizontal, showsIndicators: false) {
                                LazyVStack(alignment: .leading, spacing: 0) {
                                    ForEach(Array(file.lines.enumerated()), id: \.offset) { idx, line in
                                        let lineNo = UInt32(idx + 1)
                                        let anchored = filePins.filter { $0.startLine == lineNo }
                                        VStack(alignment: .leading, spacing: 0) {
                                            Button {
                                                guard canReview else { return }
                                                let trimmed = line.trimmingCharacters(in: .whitespaces)
                                                commentTarget = LineCommentTarget(
                                                    path: path,
                                                    line: lineNo,
                                                    snippet: trimmed.isEmpty ? nil : trimmed
                                                )
                                            } label: {
                                                HStack(alignment: .top, spacing: 10) {
                                                    Text("\(lineNo)")
                                                        .font(.caption2.monospaced())
                                                        .foregroundStyle(anchored.isEmpty ? Color(uiColor: .tertiaryLabel) : Color.accentColor)
                                                        .frame(width: 36, alignment: .trailing)
                                                    Text(line.isEmpty ? " " : line)
                                                        .font(.caption.monospaced())
                                                        .foregroundStyle(.primary)
                                                        .fixedSize(horizontal: true, vertical: false)
                                                }
                                                .padding(.horizontal, 10)
                                                .padding(.vertical, 3)
                                                .frame(maxWidth: .infinity, alignment: .leading)
                                                .contentShape(Rectangle())
                                            }
                                            .buttonStyle(.plain)

                                            ForEach(anchored) { pin in
                                                InlineReviewCommentRow(pin: pin) {
                                                    Task { await model.removeReviewPin(sessionId: sessionId, pinId: pin.pinId) }
                                                }
                                                .padding(.horizontal, 12)
                                                .padding(.vertical, 5)
                                            }
                                        }
                                    }
                                }
                                .frame(minWidth: UIScreen.main.bounds.width, alignment: .leading)
                            }
                        }
                    }
                    .background(Palette.cell)
                }
            }
        }
        .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
        .navigationTitle((path as NSString).lastPathComponent)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if canReview {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        commentTarget = LineCommentTarget(path: path, line: 0, snippet: nil)
                    } label: {
                        ToolbarIcon(systemName: "text.bubble")
                    }
                    .accessibilityLabel("Comment on file")
                }
            }
        }
        .sheet(item: $commentTarget) { target in
            ReviewCommentEditorSheet(sessionId: sessionId, target: target)
                .environmentObject(model)
                .presentationDetents([.medium])
        }
        .task {
            loading = true
            do {
                file = try await model.fetchSessionFile(sessionId: sessionId, path: path)
            } catch {
                self.error = userMessage(for: error)
            }
            loading = false
        }
    }
}

// MARK: - Inline Comment Card & Add-Comment Sheet

private struct InlineReviewCommentRow: View {
    let pin: ReviewPinModel
    let onRemove: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "text.bubble.fill")
                .font(.caption)
                .foregroundStyle(Color.accentColor)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(pin.note)
                    .font(.footnote)
                    .foregroundStyle(.primary)
                if pin.status == .applying {
                    Text("Sending…")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 6)
            if pin.status == .queued {
                Button(action: onRemove) {
                    Image(systemName: "xmark")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 22, height: 22)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Remove comment")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

private struct ReviewCommentEditorSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let sessionId: String
    let target: LineCommentTarget

    @State private var note = ""
    @State private var saving = false
    @State private var error: String?
    @FocusState private var focused: Bool

    private var canSave: Bool {
        !saving && !note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                Text(target.locationLabel)
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                    .lineLimit(1)
                    .truncationMode(.middle)

                if let snippet = target.snippet, !snippet.isEmpty {
                    Text(snippet)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }

                TextField("What should the agent change here?", text: $note, axis: .vertical)
                    .font(.body)
                    .lineLimit(3...6)
                    .focused($focused)
                    .padding(12)
                    .background(Palette.cell, in: RoundedRectangle(cornerRadius: 12, style: .continuous))

                if let error {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(Palette.red)
                }

                Spacer(minLength: 0)

                Button(saving ? "Adding…" : "Add Comment") {
                    saving = true
                    error = nil
                    Task {
                        do {
                            try await model.addReviewPin(
                                sessionId: sessionId,
                                path: target.path,
                                startLine: target.line,
                                endLine: target.line,
                                snippet: target.snippet,
                                note: note
                            )
                            dismiss()
                        } catch {
                            saving = false
                            self.error = userMessage(for: error)
                        }
                    }
                }
                .buttonStyle(CapsuleButtonStyle(fill: .accentColor, foreground: .white, height: 48))
                .disabled(!canSave)
            }
            .padding(16)
            .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
            .navigationTitle("Add Review Comment")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        dismiss()
                    } label: {
                        ToolbarIcon(systemName: "xmark")
                    }
                    .accessibilityLabel("Cancel")
                }
            }
            .onAppear { focused = true }
        }
    }
}
