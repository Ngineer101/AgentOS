import SwiftUI

// Workspace memory (hosts on protocol 19): what every session in a workspace
// can use, and the suggestions sessions leave when they end. The workspace's
// Memory screen (search, Suggestions, the memories) and the sheet that adds
// or edits a memory, or edits a suggestion before accepting it.
// Designs: "iOS — Memory", "iOS — Memory · swipe actions, old memories,
// empty", "iOS — New memory / Edit memory (sheet)", "iOS — Edit suggestion
// (sheet)".

@MainActor
private func memoryWorkspaceTitle(_ model: AppModel, _ id: String) -> String {
    guard let w = model.workspace(id) else { return "Removed workspace" }
    return w.isQuickTasks ? "Quick tasks" : w.name
}

private func memoryWhen(_ ms: Int64) -> String {
    Date(timeIntervalSince1970: TimeInterval(ms) / 1000).formatted(.relative(presentation: .named))
}

/// What the memory sheet is for.
enum MemoryEditTarget: Identifiable {
    case new
    case memory(MemoryModel)
    case proposal(MemoryProposalModel)

    var id: String {
        switch self {
        case .new: return "new"
        case let .memory(m): return m.memoryId
        case let .proposal(p): return p.proposalId
        }
    }
}

// MARK: - The screen

struct MemoryView: View {
    @EnvironmentObject private var model: AppModel
    let workspaceId: String

    @AppStorage("memoryShowOld") private var showOld = false
    @State private var search = ""
    /// The host's matches for the search, by id (nil while not searching).
    @State private var results: [String]?
    @State private var loadError: String?
    @State private var actionError: String?
    @State private var editing: MemoryEditTarget?
    /// Asking before deleting.
    @State private var deleting: MemoryModel?
    /// Suggestions being accepted or rejected.
    @State private var resolving: Set<String> = []

    private var loaded: Bool { model.memories[workspaceId] != nil }
    private var all: [MemoryModel] { model.memories[workspaceId] ?? [] }
    private var live: [MemoryModel] { all.filter(\.isLive) }
    private var old: [MemoryModel] { all.filter { !$0.isLive } }
    private var proposals: [MemoryProposalModel] { model.memoryProposals[workspaceId] ?? [] }
    private var query: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var searching: Bool { !query.isEmpty }
    /// The matches, kept current as memories change.
    private var hits: [MemoryModel] {
        (results ?? []).compactMap { id in all.first { $0.memoryId == id } }.filter { showOld || $0.isLive }
    }
    private var searchKey: String { "\(showOld)\n\(query)" }
    private var title: String { memoryWorkspaceTitle(model, workspaceId) }

    var body: some View {
        List {
            if let actionError {
                Section {
                    Text(actionError).foregroundStyle(Palette.red)
                }
            }
            if searching {
                if !hits.isEmpty {
                    Section {
                        ForEach(hits) { m in row(m) }
                    }
                }
            } else {
                if !proposals.isEmpty {
                    Section {
                        ForEach(proposals) { p in proposalRow(p) }
                    } header: {
                        GroupHeader("Suggestions")
                    } footer: {
                        Text("Suggested when sessions ended. Nothing changes until you accept.")
                    }
                }
                if !live.isEmpty {
                    Section {
                        ForEach(live) { m in row(m) }
                    } header: {
                        GroupHeader("Memories")
                    } footer: {
                        Text("Every session in \(title) can use these. Pinned ones go to each new session. Swipe right to pin; swipe left to retire or delete.")
                    }
                }
                if showOld, !old.isEmpty {
                    Section {
                        ForEach(old) { m in row(m) }
                    } header: {
                        GroupHeader("Old")
                    } footer: {
                        Text("Retired or replaced. Sessions don't get these; they are kept so why something changed stays answerable.")
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search memories")
        .navigationTitle("Memory")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 0) {
                    Text("Memory")
                        .font(.headline)
                    Text(title)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .accessibilityElement(children: .combine)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Toggle(isOn: $showOld) {
                        Label("Show Old", systemImage: "clock.arrow.circlepath")
                    }
                } label: {
                    ToolbarIcon(systemName: "ellipsis")
                }
                .accessibilityLabel("More")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    editing = .new
                } label: {
                    ToolbarIcon(systemName: "plus")
                }
                .accessibilityLabel("New Memory")
                .disabled(!model.link.isOnline || !loaded)
            }
        }
        .overlay {
            if !loaded {
                if let loadError {
                    ContentUnavailableView(
                        "Couldn't Load Memory",
                        systemImage: "exclamationmark.triangle",
                        description: Text(loadError)
                    )
                } else if !model.hostSupportsMemory {
                    ContentUnavailableView(
                        "Update AgentOS",
                        systemImage: "brain",
                        description: Text("Update agenthostd on \(model.hostName) to keep memories with your workspaces.")
                    )
                } else if model.link.isOnline {
                    ProgressView()
                } else {
                    ContentUnavailableView(
                        "Not Connected",
                        systemImage: "wifi.slash",
                        description: Text("Memory loads when the host is reachable.")
                    )
                }
            } else if searching {
                if results != nil && hits.isEmpty {
                    ContentUnavailableView.search(text: query)
                }
            } else if live.isEmpty && proposals.isEmpty && (!showOld || old.isEmpty) {
                ContentUnavailableView {
                    Label("No Memories", systemImage: "brain")
                } description: {
                    Text("Agents save what's worth knowing about this project, and suggest more when a session ends. Every session here can use them.")
                } actions: {
                    Button("New Memory") { editing = .new }
                        .disabled(!model.link.isOnline)
                }
            }
        }
        .task { await load() }
        .task(id: searchKey) { await runSearch() }
        .refreshable { await load() }
        .sheet(item: $editing) { target in
            MemoryEditorView(workspaceId: workspaceId, target: target)
                .environmentObject(model)
        }
        .confirmationDialog(
            "Delete this memory?",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            titleVisibility: .visible,
            presenting: deleting
        ) { m in
            Button("Delete Memory", role: .destructive) { delete(m) }
        } message: { _ in
            Text("It's gone for good. If it replaced older memories, they come back. Retire it instead to keep it as history.")
        }
    }

    // MARK: Memories

    private func row(_ m: MemoryModel) -> some View {
        Button {
            editing = .memory(m)
        } label: {
            MemoryRow(memory: m)
        }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            if m.isLive {
                Button {
                    setPinned(m, !m.pinned)
                } label: {
                    Label(m.pinned ? "Unpin" : "Pin", systemImage: m.pinned ? "pin.slash" : "pin")
                }
                .tint(.orange)
            }
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            Button(role: .destructive) {
                deleting = m
            } label: {
                Label("Delete", systemImage: "trash")
            }
            if !m.isSuperseded {
                Button {
                    setRetired(m, !m.isRetired)
                } label: {
                    Label(m.isRetired ? "Bring Back" : "Retire",
                          systemImage: m.isRetired ? "arrow.uturn.backward" : "archivebox")
                }
            }
        }
        .contextMenu {
            Button {
                editing = .memory(m)
            } label: {
                Label("Edit", systemImage: "pencil")
            }
            if m.isLive {
                Button {
                    setPinned(m, !m.pinned)
                } label: {
                    Label(m.pinned ? "Unpin" : "Pin", systemImage: m.pinned ? "pin.slash" : "pin")
                }
            }
            if !m.isSuperseded {
                Button {
                    setRetired(m, !m.isRetired)
                } label: {
                    Label(m.isRetired ? "Bring Back" : "Retire",
                          systemImage: m.isRetired ? "arrow.uturn.backward" : "archivebox")
                }
            }
            Button(role: .destructive) {
                deleting = m
            } label: {
                Label("Delete", systemImage: "trash")
            }
        }
    }

    // MARK: Suggestions

    private func proposalRow(_ p: MemoryProposalModel) -> some View {
        let busy = resolving.contains(p.proposalId)
        return VStack(alignment: .leading, spacing: 4) {
            MemoryProposalSummary(proposal: p)
            HStack(spacing: 8) {
                Button("Accept") { resolve(p, accept: true) }
                    .buttonStyle(.borderedProminent)
                    .fontWeight(.semibold)
                Button("Edit") { editing = .proposal(p) }
                    .buttonStyle(.bordered)
                Button("Reject", role: .destructive) { resolve(p, accept: false) }
                    .buttonStyle(.bordered)
                if busy {
                    ProgressView()
                        .padding(.leading, 4)
                }
            }
            .controlSize(.small)
            .buttonBorderShape(.capsule)
            .disabled(busy || !model.link.isOnline)
            .padding(.top, 6)
        }
        .padding(.vertical, 4)
    }

    // MARK: Actions

    private func load() async {
        guard model.link.isOnline else { return }
        do {
            try await model.loadMemories(workspaceId)
            loadError = nil
        } catch {
            loadError = userMessage(for: error)
        }
    }

    /// The host's search, a moment after typing stops.
    private func runSearch() async {
        let q = query
        guard !q.isEmpty else {
            results = nil
            return
        }
        try? await Task.sleep(nanoseconds: 300_000_000)
        guard !Task.isCancelled, model.link.isOnline else { return }
        do {
            let list = try await model.searchMemories(workspaceId, query: q, includeOld: showOld)
            guard !Task.isCancelled else { return }
            results = list.map(\.memoryId)
            actionError = nil
        } catch {
            guard !Task.isCancelled else { return }
            actionError = userMessage(for: error)
        }
    }

    private func setPinned(_ m: MemoryModel, _ pinned: Bool) {
        actionError = nil
        Task {
            do {
                try await model.setMemoryPinned(m.memoryId, pinned)
            } catch {
                actionError = userMessage(for: error)
            }
        }
    }

    private func setRetired(_ m: MemoryModel, _ retired: Bool) {
        actionError = nil
        Task {
            do {
                try await model.setMemoryRetired(m.memoryId, retired)
            } catch {
                actionError = userMessage(for: error)
            }
        }
    }

    private func delete(_ m: MemoryModel) {
        actionError = nil
        Task {
            do {
                try await model.deleteMemory(m.memoryId)
            } catch {
                actionError = userMessage(for: error)
            }
        }
    }

    private func resolve(_ p: MemoryProposalModel, accept: Bool) {
        actionError = nil
        resolving.insert(p.proposalId)
        Task {
            do {
                try await model.resolveProposal(p, accept: accept)
            } catch {
                actionError = userMessage(for: error)
            }
            resolving.remove(p.proposalId)
        }
    }
}

/// A memory in the list: its text, why, and where it came from.
struct MemoryRow: View {
    var memory: MemoryModel

    private var meta: String {
        var parts: [String] = []
        if memory.isSuperseded {
            parts.append("Replaced")
        } else if let r = memory.retiredAt {
            parts.append("Retired \(memoryWhen(r))")
        } else if memory.pinned {
            parts.append("Pinned")
        }
        parts.append(memory.kind.label)
        parts.append(memory.sourceLabel)
        parts.append(memoryWhen(memory.createdAt))
        if memory.useCount > 0 {
            parts.append("used \(memory.useCount) \(memory.useCount == 1 ? "time" : "times")")
        }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(memory.text)
                .foregroundStyle(memory.isLive ? Color.primary : Color.secondary)
                .lineLimit(4)
                .multilineTextAlignment(.leading)
            if memory.isLive, !memory.why.isEmpty {
                Text(memory.why)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
            }
            HStack(spacing: 4) {
                if memory.isLive && memory.pinned {
                    Image(systemName: "pin.fill")
                        .font(.caption2)
                        .accessibilityHidden(true)
                }
                Text(meta)
                    .lineLimit(1)
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 2)
        .contentShape(Rectangle())
    }
}

/// What a suggestion would do: its kind and session, the new text and why,
/// and the memory it replaces or retires.
struct MemoryProposalSummary: View {
    @EnvironmentObject private var model: AppModel
    var proposal: MemoryProposalModel

    private var target: MemoryModel? { proposal.targetMemoryId.flatMap { model.memory($0) } }

    private var headline: String {
        var s: String
        switch proposal.action {
        case "supersede": s = "Replaces a memory · \(proposal.kind.label)"
        case "retire": s = "No longer true"
        default: s = "New \(proposal.kind.label.lowercased())"
        }
        let session = model.session(proposal.sessionId).map { model.sessionTitle($0) } ?? proposal.sessionTitle
        if let session, !session.isEmpty {
            s += " · from \u{201c}\(session)\u{201d}"
        }
        return s
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(headline)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .lineLimit(1)
            if proposal.isRetire {
                Text(target?.text ?? "A memory no longer in the list")
                    .strikethrough()
                    .foregroundStyle(.secondary)
                if !proposal.why.isEmpty {
                    Text(proposal.why)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            } else {
                Text(proposal.text)
                if !proposal.why.isEmpty {
                    Text(proposal.why)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                if proposal.isSupersede {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: "arrow.left.arrow.right")
                            .font(.caption)
                            .accessibilityHidden(true)
                        Text(target?.text ?? "A memory no longer in the list")
                            .strikethrough(target != nil)
                    }
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("Replaces: \(target?.text ?? "a memory no longer in the list")")
                }
            }
        }
    }
}

// MARK: - The sheet

/// New Memory, Edit Memory, or Edit Suggestion: the text, why, kind and (for
/// memories) pinned. A suggestion is accepted with the edits, or rejected.
struct MemoryEditorView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let workspaceId: String
    let target: MemoryEditTarget

    @State private var text = ""
    @State private var why = ""
    @State private var kind: MemoryKind = .fact
    @State private var pinned = false
    @State private var filled = false
    @State private var saving = false
    @State private var error: String?
    @FocusState private var focused: Bool

    private var proposal: MemoryProposalModel? {
        if case let .proposal(p) = target { return p }
        return nil
    }

    private var editingMemory: MemoryModel? {
        if case let .memory(m) = target { return model.memory(m.memoryId) ?? m }
        return nil
    }

    /// A retire suggestion has only its reason to edit.
    private var isRetire: Bool { proposal?.isRetire == true }

    private var navTitle: String {
        switch target {
        case .new: return "New Memory"
        case .memory: return "Edit Memory"
        case .proposal: return "Edit Suggestion"
        }
    }

    private var confirmLabel: String {
        switch target {
        case .new: return "Add"
        case .memory: return "Save"
        case .proposal: return "Accept"
        }
    }

    private var canConfirm: Bool {
        (isRetire || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) && !saving && model.link.isOnline
    }

    var body: some View {
        NavigationStack {
            Form {
                if let p = proposal, let id = p.targetMemoryId {
                    Section {
                        Text(model.memory(id)?.text ?? "A memory no longer in the list")
                            .strikethrough(model.memory(id) != nil)
                            .foregroundStyle(.secondary)
                    } header: {
                        GroupHeader(p.isRetire ? "No longer true" : "Replaces")
                    }
                }
                if !isRetire {
                    Section {
                        TextField("What to remember", text: $text, axis: .vertical)
                            .lineLimit(3...10)
                            .focused($focused)
                    } header: {
                        GroupHeader(proposal?.isSupersede == true ? "New memory" : "Memory")
                    }
                }
                Section {
                    TextField(isRetire ? "Why it's no longer true" : "Optional", text: $why, axis: .vertical)
                        .lineLimit(2...8)
                } header: {
                    GroupHeader("Why")
                }
                if !isRetire {
                    Section {
                        Picker("Kind", selection: $kind) {
                            ForEach(MemoryKind.allCases) { k in
                                Text(k.label).tag(k)
                            }
                        }
                        if proposal == nil {
                            Toggle("Pinned", isOn: $pinned)
                        }
                    } footer: {
                        Text(kindFooter)
                    }
                }
                if let m = editingMemory {
                    Section {
                        LabeledContent("From", value: "\(m.sourceLabel) · \(memoryWhen(m.createdAt))")
                        if let sid = m.sessionId {
                            LabeledContent("Session", value: model.session(sid).map { model.sessionTitle($0) } ?? "An archived session")
                        }
                    } footer: {
                        if m.useCount > 0 {
                            Text("Given to sessions \(m.useCount) \(m.useCount == 1 ? "time" : "times").")
                        }
                    }
                }
                if let error {
                    Section {
                        Text(error).foregroundStyle(Palette.red)
                    }
                }
                if let p = proposal {
                    Section {
                        Button("Reject Suggestion", role: .destructive) { reject(p) }
                            .frame(maxWidth: .infinity)
                            .disabled(saving || !model.link.isOnline)
                    }
                }
            }
            .navigationTitle(navTitle)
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
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        confirmButton
                    }
                }
            }
            .onAppear(perform: fill)
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    private var kindFooter: String {
        let base = "One fact, decision, convention or gotcha. Don't put secrets here: every session in \(memoryWorkspaceTitle(model, workspaceId)) can read it."
        if proposal != nil {
            return "Suggested when a session ended. Accepting keeps any memory it replaces as history. " + base
        }
        return "Pinned memories go to every new session; the rest when they match. " + base
    }

    @ViewBuilder
    private var confirmButton: some View {
        if #available(iOS 26, *) {
            Button(confirmLabel, action: confirm)
                .buttonStyle(.glassProminent)
                .fontWeight(.semibold)
                .disabled(!canConfirm)
        } else {
            Button(action: confirm) {
                Text(confirmLabel)
                    .fontWeight(.semibold)
                    .padding(.horizontal, 4)
            }
            .buttonStyle(.borderedProminent)
            .buttonBorderShape(.capsule)
            .disabled(!canConfirm)
        }
    }

    private func fill() {
        guard !filled else { return }
        filled = true
        switch target {
        case .new:
            focused = true
        case let .memory(m):
            let current = model.memory(m.memoryId) ?? m
            text = current.text
            why = current.why
            kind = current.kind
            pinned = current.pinned
        case let .proposal(p):
            text = p.text
            why = p.why
            kind = p.kind
        }
    }

    private func confirm() {
        saving = true
        error = nil
        Task {
            do {
                switch target {
                case .new:
                    try await model.createMemory(workspaceId: workspaceId, text: text, why: why, kind: kind, pinned: pinned)
                case let .memory(m):
                    try await model.updateMemory(m.memoryId, text: text, why: why, kind: kind, pinned: pinned)
                case let .proposal(p):
                    if p.isRetire {
                        try await model.resolveProposal(p, accept: true, why: why)
                    } else {
                        try await model.resolveProposal(p, accept: true, text: text, why: why, kind: kind)
                    }
                }
                saving = false
                dismiss()
            } catch {
                saving = false
                self.error = userMessage(for: error)
            }
        }
    }

    private func reject(_ p: MemoryProposalModel) {
        saving = true
        error = nil
        Task {
            do {
                try await model.resolveProposal(p, accept: false)
                saving = false
                dismiss()
            } catch {
                saving = false
                self.error = userMessage(for: error)
            }
        }
    }
}
