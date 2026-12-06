import SwiftUI

// Workspace memory notebook (protocol 26): Brief + Topic Pages, background
// consolidation, and a reversible changelog.

@MainActor
private func memoryWorkspaceTitle(_ model: AppModel, _ id: String) -> String {
    guard let w = model.workspace(id) else { return "Removed workspace" }
    return w.isQuickTasks ? "Quick tasks" : w.name
}

private func memoryWhen(_ ms: Int64) -> String {
    Date(timeIntervalSince1970: TimeInterval(ms) / 1000).formatted(.relative(presentation: .named))
}

enum MemoryTab: String, CaseIterable, Identifiable {
    case pages = "Pages"
    case history = "History"
    var id: String { rawValue }
}

enum MemoryEditTarget: Identifiable {
    case brief(MemoryPageModel?)
    case newTopic
    case topic(MemoryPageModel)

    var id: String {
        switch self {
        case .brief: return "brief"
        case .newTopic: return "new-topic"
        case let .topic(p): return p.slug
        }
    }
}

struct MemoryView: View {
    @EnvironmentObject private var model: AppModel
    let workspaceId: String

    @State private var tab: MemoryTab = .pages
    @State private var search = ""
    @State private var searchResult: MemoryPagesResultModel?
    @State private var loadError: String?
    @State private var actionError: String?
    @State private var editing: MemoryEditTarget?
    @State private var deleting: MemoryPageModel?
    @State private var expandedRevs: Set<String> = []
    @State private var reverting: Set<String> = []

    private var loaded: Bool { model.memoryPages[workspaceId] != nil }
    private var state: MemoryPagesResultModel { model.memoryPages[workspaceId] ?? MemoryPagesResultModel() }
    private var revisions: [MemoryRevisionModel] { model.memoryRevisions[workspaceId] ?? [] }
    private var query: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var searching: Bool { !query.isEmpty }
    private var title: String { memoryWorkspaceTitle(model, workspaceId) }

    var body: some View {
        List {
            Section {
                Picker("View", selection: $tab) {
                    ForEach(MemoryTab.allCases) { t in
                        Text(t.rawValue).tag(t)
                    }
                }
                .pickerStyle(.segmented)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
            }

            if let actionError {
                Section {
                    Text(actionError).foregroundStyle(Palette.red)
                }
            }
            if let err = state.lastError {
                Section {
                    Text("Last consolidation error: \(err)").foregroundStyle(Palette.red)
                }
            }

            if tab == .pages {
                pagesSections
            } else {
                historySections
            }
        }
        .listStyle(.insetGrouped)
        .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search pages")
        .navigationTitle("Memory")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 0) {
                    Text("Memory").font(.headline)
                    Text(title).font(.caption).foregroundStyle(.secondary)
                }
                .accessibilityElement(children: .combine)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    consolidateNow()
                } label: {
                    if state.consolidating {
                        ProgressView()
                    } else {
                        ToolbarIcon(systemName: "sparkles")
                    }
                }
                .accessibilityLabel("Consolidate Now")
                .disabled(!model.link.isOnline || !loaded || state.consolidating)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    editing = .newTopic
                } label: {
                    ToolbarIcon(systemName: "plus")
                }
                .accessibilityLabel("New Topic Page")
                .disabled(!model.link.isOnline || !loaded)
            }
        }
        .overlay {
            if !loaded {
                if let loadError {
                    ContentUnavailableView("Couldn't Load Memory", systemImage: "exclamationmark.triangle", description: Text(loadError))
                } else if !model.hostSupportsMemory {
                    ContentUnavailableView("Update AgentOS", systemImage: "brain", description: Text("Update agenthostd on \(model.hostName) for the workspace memory notebook."))
                } else if model.link.isOnline {
                    ProgressView()
                } else {
                    ContentUnavailableView("Not Connected", systemImage: "wifi.slash", description: Text("Memory loads when the host is reachable."))
                }
            } else if tab == .pages && !searching && state.brief == nil && state.topics.isEmpty {
                ContentUnavailableView {
                    Label("No Memory Yet", systemImage: "brain")
                } description: {
                    Text("A shared Brief and Topic Pages for \(title), updated automatically as sessions finish.")
                } actions: {
                    Button("Write Brief") { editing = .brief(nil) }
                        .disabled(!model.link.isOnline)
                    Button("New Topic") { editing = .newTopic }
                        .disabled(!model.link.isOnline)
                }
            } else if tab == .history && revisions.isEmpty {
                ContentUnavailableView("No Changes Yet", systemImage: "clock.arrow.circlepath", description: Text("Every edit, agent update, and consolidation appears here with one-tap revert."))
            }
        }
        .task { await load() }
        .task(id: tab) {
            if tab == .history { await loadHistory() }
        }
        .task(id: query) { await runSearch() }
        .refreshable {
            await load()
            if tab == .history { await loadHistory() }
        }
        .sheet(item: $editing) { target in
            MemoryPageEditorView(workspaceId: workspaceId, target: target)
                .environmentObject(model)
        }
        .confirmationDialog(
            "Delete this page?",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            titleVisibility: .visible,
            presenting: deleting
        ) { p in
            Button("Delete Page", role: .destructive) { deletePage(p) }
        } message: { _ in
            Text("Sessions won't see this page anymore. You can restore it anytime from History.")
        }
    }

    @ViewBuilder
    private var pagesSections: some View {
        let shown = searching ? (searchResult ?? MemoryPagesResultModel()) : state

        if !searching || shown.brief != nil {
            Section {
                if let brief = shown.brief {
                    Button {
                        editing = .brief(brief)
                    } label: {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(brief.body)
                                .foregroundStyle(.primary)
                                .multilineTextAlignment(.leading)
                            Text("v\(brief.version) · \(brief.actorLabel) · \(memoryWhen(brief.updatedAt))")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 4)
                    }
                    .swipeActions(edge: .trailing) {
                        Button(role: .destructive) { deleting = brief } label: {
                            Label("Clear", systemImage: "trash")
                        }
                    }
                } else {
                    Button("Write Brief") { editing = .brief(nil) }
                        .disabled(!model.link.isOnline)
                }
            } header: {
                GroupHeader("Workspace Brief")
            } footer: {
                Text(statusFooter)
            }
        }

        if !shown.topics.isEmpty {
            Section {
                ForEach(shown.topics) { page in
                    Button {
                        editing = .topic(page)
                    } label: {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Text(page.title).font(.body.weight(.medium)).foregroundStyle(.primary)
                                Spacer()
                                Text("v\(page.version)").font(.caption).foregroundStyle(.secondary)
                            }
                            if !page.summary.isEmpty {
                                Text(page.summary)
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                            }
                            Text("\(page.slug) · \(page.actorLabel) · \(memoryWhen(page.updatedAt))")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 2)
                    }
                    .swipeActions(edge: .trailing) {
                        Button(role: .destructive) { deleting = page } label: {
                            Label("Delete", systemImage: "trash")
                        }
                    }
                }
            } header: {
                GroupHeader("Topic Pages (\(shown.topics.count)/\(RPC.maxTopicsPerWorkspace))")
            } footer: {
                Text("Every session starts with the Brief and a one-line Topic Index. Agents read full pages on demand.")
            }
        }
    }

    @ViewBuilder
    private var historySections: some View {
        if !revisions.isEmpty {
            Section {
                ForEach(revisions) { rev in
                    revisionRow(rev)
                }
            } header: {
                GroupHeader("Changelog")
            } footer: {
                Text("Reverting restores the prior state of every page changed in that revision.")
            }
        }
    }

    private func revisionRow(_ rev: MemoryRevisionModel) -> some View {
        let expanded = expandedRevs.contains(rev.revisionId)
        let busy = reverting.contains(rev.revisionId)
        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(rev.actorLabel)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(rev.actor == .consolidation ? Color.accentColor : .secondary)
                Spacer()
                Text(memoryWhen(rev.createdAt))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            Text(rev.summary.isEmpty ? "Updated memory" : rev.summary)
                .foregroundStyle(rev.isReverted ? .secondary : .primary)
            if !rev.changes.isEmpty {
                let tags = rev.changes.map { ch -> String in
                    let sym = ch.action == "created" ? "+" : (ch.action == "deleted" ? "-" : "~")
                    return "\(sym) \(ch.slug)"
                }.joined(separator: "  ·  ")
                Text(rev.isReverted ? "\(tags) · Reverted" : tags)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if expanded {
                ForEach(rev.changes) { ch in
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(ch.action.capitalized) `\(ch.slug)`")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        if let before = ch.before {
                            Text("Before: \(before.body)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(6)
                        }
                        if let after = ch.after {
                            Text("After: \(after.body)")
                                .font(.caption)
                                .foregroundStyle(.primary)
                                .lineLimit(6)
                        }
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 8))
                }
            }
            HStack(spacing: 10) {
                if !rev.changes.isEmpty {
                    Button(expanded ? "Hide Diff" : "View Diff") {
                        if expanded { expandedRevs.remove(rev.revisionId) } else { expandedRevs.insert(rev.revisionId) }
                    }
                    .buttonStyle(.bordered)
                }
                if !rev.isReverted && !rev.changes.isEmpty {
                    Button("Revert") { revert(rev) }
                        .buttonStyle(.bordered)
                        .disabled(busy || !model.link.isOnline)
                    if busy { ProgressView() }
                }
            }
            .controlSize(.small)
            .padding(.top, 2)
        }
        .padding(.vertical, 4)
    }

    private var statusFooter: String {
        if state.consolidating {
            return "Consolidating recent sessions in the background…"
        }
        var parts: [String] = []
        if state.pendingSessions > 0 {
            let n = state.pendingSessions
            parts.append("\(n) substantive \(n == 1 ? "session" : "sessions") since last consolidation (auto-runs at \(RPC.consolidateThreshold))")
        }
        if let ts = state.lastConsolidatedAt {
            parts.append("Last consolidated \(memoryWhen(ts))")
        }
        if parts.isEmpty {
            return "Always injected at session start. Keep it crisp: standing rules, key invariants, and top gotchas."
        }
        return parts.joined(separator: " · ")
    }

    // MARK: Actions

    private func load() async {
        guard model.link.isOnline else { return }
        do {
            try await model.loadMemoryPages(workspaceId)
            loadError = nil
        } catch {
            loadError = userMessage(for: error)
        }
    }

    private func loadHistory() async {
        guard model.link.isOnline else { return }
        do {
            try await model.loadMemoryRevisions(workspaceId)
        } catch {
            actionError = userMessage(for: error)
        }
    }

    private func runSearch() async {
        let q = query
        guard !q.isEmpty else {
            searchResult = nil
            return
        }
        try? await Task.sleep(nanoseconds: 300_000_000)
        guard !Task.isCancelled, model.link.isOnline else { return }
        do {
            let res = try await model.searchMemoryPages(workspaceId, query: q)
            guard !Task.isCancelled else { return }
            searchResult = res
            actionError = nil
        } catch {
            guard !Task.isCancelled else { return }
            actionError = userMessage(for: error)
        }
    }

    private func consolidateNow() {
        actionError = nil
        Task {
            do {
                _ = try await model.consolidateMemory(workspaceId)
            } catch {
                actionError = userMessage(for: error)
            }
        }
    }

    private func deletePage(_ p: MemoryPageModel) {
        actionError = nil
        Task {
            do {
                try await model.deleteMemoryPage(workspaceId: workspaceId, slug: p.slug)
            } catch {
                actionError = userMessage(for: error)
            }
        }
    }

    private func revert(_ rev: MemoryRevisionModel) {
        actionError = nil
        reverting.insert(rev.revisionId)
        Task {
            do {
                try await model.revertMemoryRevision(rev.revisionId, workspaceId: workspaceId)
            } catch {
                actionError = userMessage(for: error)
            }
            reverting.remove(rev.revisionId)
        }
    }
}

struct MemoryPageEditorView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let workspaceId: String
    let target: MemoryEditTarget

    @State private var slug = ""
    @State private var title = ""
    @State private var summary = ""
    @State private var bodyText = ""
    @State private var expectedVersion: Int64?
    @State private var filled = false
    @State private var saving = false
    @State private var error: String?

    private var isBrief: Bool {
        if case .brief = target { return true }
        return false
    }

    private var isNewTopic: Bool {
        if case .newTopic = target { return true }
        return false
    }

    private var canSave: Bool {
        let hasBody = !bodyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let hasMeta = isBrief || (!title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        return hasBody && hasMeta && !saving && model.link.isOnline
    }

    var body: some View {
        NavigationStack {
            Form {
                if !isBrief {
                    Section {
                        TextField("Title (e.g. Testing & CI)", text: $title)
                        if isNewTopic {
                            TextField("Slug (optional, e.g. testing-ci)", text: $slug)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                        }
                        TextField("One-line summary for the Topic Index", text: $summary)
                    } header: {
                        GroupHeader("Topic Page")
                    }
                }
                Section {
                    TextField(isBrief ? "Standing rules, key invariants, and top gotchas" : "Timeless project notes (Markdown)", text: $bodyText, axis: .vertical)
                        .lineLimit(6...20)
                } header: {
                    GroupHeader("Markdown")
                } footer: {
                    Text(isBrief ? "Up to \(RPC.maxBriefText) characters. Always given to every new session." : "Up to \(RPC.maxTopicText) characters. Never store secrets here.")
                }
                if let error {
                    Section {
                        Text(error).foregroundStyle(Palette.red)
                    }
                }
            }
            .navigationTitle(isBrief ? "Workspace Brief" : (isNewTopic ? "New Topic Page" : title))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { ToolbarIcon(systemName: "xmark") }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button("Save", action: save)
                            .fontWeight(.semibold)
                            .disabled(!canSave)
                    }
                }
            }
            .onAppear(perform: fill)
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    private func fill() {
        guard !filled else { return }
        filled = true
        switch target {
        case let .brief(p):
            slug = RPC.briefSlug
            title = "Brief"
            summary = ""
            bodyText = p?.body ?? ""
            expectedVersion = p?.version
        case .newTopic:
            slug = ""
            title = ""
            summary = ""
            bodyText = ""
            expectedVersion = nil
        case let .topic(p):
            slug = p.slug
            title = p.title
            summary = p.summary
            bodyText = p.body
            expectedVersion = p.version
        }
    }

    private func save() {
        saving = true
        error = nil
        let effectiveSlug = isBrief ? RPC.briefSlug : (slug.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? title : slug)
        let effectiveTitle = isBrief ? "Brief" : title
        Task {
            do {
                try await model.saveMemoryPage(
                    workspaceId: workspaceId,
                    slug: effectiveSlug,
                    title: effectiveTitle,
                    summary: summary,
                    body: bodyText,
                    expectedVersion: expectedVersion
                )
                saving = false
                dismiss()
            } catch {
                saving = false
                self.error = userMessage(for: error)
            }
        }
    }
}
