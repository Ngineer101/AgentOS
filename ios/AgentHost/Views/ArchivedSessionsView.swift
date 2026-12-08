import SwiftUI

/// Settings → Archived Sessions: sessions hidden from the list. Tap one to
/// read its transcript; swipe to unarchive, or the other way to resume it
/// (back in the list and live again, with its conversation). They can't be
/// deleted (the host's event log is append-only).
struct ArchivedSessionsView: View {
    @EnvironmentObject private var model: AppModel
    @State private var search = ""
    @State private var error: String?
    @State private var forkRequest: ForkRequest?

    private var sessions: [SessionInfo] {
        let all = model.archivedSessions ?? []
        let q = search.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return all }
        return all.filter {
            ($0.title ?? "").localizedCaseInsensitiveContains(q)
                || model.agentLabel($0).localizedCaseInsensitiveContains(q)
                || model.workspaceName($0.workspaceId).localizedCaseInsensitiveContains(q)
        }
    }

    var body: some View {
        List {
            if let error {
                Section {
                    Text(error).foregroundStyle(Palette.red)
                }
            }
            Section {
                ForEach(sessions) { s in
                    NavigationLink(value: Route.session(s.sessionId)) {
                        ArchivedSessionRow(session: s)
                    }
                    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                        Button {
                            unarchive(s)
                        } label: {
                            Label("Unarchive", systemImage: "tray.and.arrow.up")
                        }
                        .tint(.accentColor)
                    }
                    .swipeActions(edge: .leading, allowsFullSwipe: false) {
                        if model.canResume(s) {
                            Button {
                                resume(s)
                            } label: {
                                Label("Resume", systemImage: "play.fill")
                            }
                            .tint(.green)
                        }
                    }
                    .contextMenu {
                        if model.canFork(s) {
                            Button {
                                forkRequest = ForkRequest(sessionId: s.sessionId)
                            } label: {
                                Label("Fork Session", systemImage: "arrow.triangle.branch")
                            }
                        }
                        if model.canResume(s) {
                            Button {
                                resume(s)
                            } label: {
                                Label("Resume", systemImage: "play")
                            }
                        }
                        Button {
                            unarchive(s)
                        } label: {
                            Label("Unarchive", systemImage: "tray.and.arrow.up")
                        }
                    }
                }
            } footer: {
                if !(model.archivedSessions ?? []).isEmpty && search.isEmpty {
                    Text("Archived sessions have ended. Unarchive one to show it in the list again, or resume it to carry on where it stopped.")
                }
            }
        }
        .listStyle(.insetGrouped)
        .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search archived")
        .navigationTitle("Archived Sessions")
        .navigationBarTitleDisplayMode(.inline)
        .overlay {
            if model.archivedSessions == nil {
                if model.link.isOnline {
                    ProgressView()
                } else {
                    ContentUnavailableView(
                        "Not Connected",
                        systemImage: "wifi.slash",
                        description: Text("Archived sessions load when the host is reachable.")
                    )
                }
            } else if model.archivedSessions?.isEmpty == true {
                ContentUnavailableView(
                    "No Archived Sessions",
                    systemImage: "archivebox",
                    description: Text("Swipe a session in the list to archive it.")
                )
            } else if sessions.isEmpty {
                ContentUnavailableView.search(text: search)
            }
        }
        .task { await model.refreshArchived() }
        .refreshable { await model.refreshArchived() }
        .forkFlow($forkRequest) { forked in
            model.openSessionRequest = forked.sessionId
        }
    }

    private func resume(_ s: SessionInfo) {
        Task {
            do {
                try await model.resume(s.sessionId)
                error = nil
            } catch {
                self.error = userMessage(for: error)
            }
        }
    }

    private func unarchive(_ s: SessionInfo) {
        Task {
            do {
                try await model.unarchive(s.sessionId)
                error = nil
            } catch {
                self.error = userMessage(for: error)
            }
        }
    }
}

struct ArchivedSessionRow: View {
    @EnvironmentObject private var model: AppModel
    let session: SessionInfo

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(model.sessionTitle(session))
                .lineLimit(1)
            Text(detail)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }

    /// "Codex · relay · Archived 12 Nov".
    private var detail: String {
        let place = model.isQuickTasks(session.workspaceId) ? "Quick task" : model.workspaceName(session.workspaceId)
        var parts = [model.agentLabel(session), place]
        if let at = session.archivedAt {
            parts.append("Archived \(dateFromMillis(at).formatted(.dateTime.day().month(.abbreviated)))")
        }
        return parts.joined(separator: " · ")
    }
}

extension View {
    /// Archive `candidate` when set, at once, live or ended (archiving a
    /// live session ends it). `onArchived` runs after the host confirmed.
    func archiveFlow(_ candidate: Binding<SessionInfo?>, onArchived: @escaping () -> Void = {}) -> some View {
        modifier(ArchiveFlow(candidate: candidate, onArchived: onArchived))
    }

    /// Fork `request` when set: inspects worktree dirty state / checkpoint availability,
    /// prompts when there is a choice to make, and calls `onForked` with the new session.
    func forkFlow(_ request: Binding<ForkRequest?>, onForked: @escaping (SessionInfo) -> Void = { _ in }) -> some View {
        modifier(ForkFlow(request: request, onForked: onForked))
    }
}

/// Identifies a pending fork (optionally anchored at an earlier ACP cursor).
struct ForkRequest: Equatable {
    var sessionId: String
    var cursorId: String? = nil
}

private struct ForkConfirmation {
    var request: ForkRequest
    var preview: SessionForkPreviewModel
}

private struct ForkFlow: ViewModifier {
    @EnvironmentObject private var model: AppModel
    @Binding var request: ForkRequest?
    var onForked: (SessionInfo) -> Void

    @State private var confirmation: ForkConfirmation?
    @State private var error: String?

    func body(content: Content) -> some View {
        content
            .onChange(of: request) { _, next in
                guard let next else { return }
                request = nil
                start(next)
            }
            .confirmationDialog(
                dialogTitle,
                isPresented: Binding(
                    get: { confirmation != nil },
                    set: { if !$0 { confirmation = nil } }
                ),
                titleVisibility: .visible
            ) {
                if let c = confirmation {
                    if c.preview.hasCheckpoint {
                        Button("Restore Files from This Point") {
                            perform(c.request, files: .checkpoint)
                        }
                        if c.preview.hasDirtyFiles {
                            Button("Keep Current Uncommitted Changes") {
                                perform(c.request, files: .includeUncommitted)
                            }
                            Button("Branch from Current Last Commit") {
                                perform(c.request, files: .lastCommit)
                            }
                        } else {
                            Button("Keep Current Branch Files") {
                                perform(c.request, files: .lastCommit)
                            }
                        }
                    } else {
                        Button("Include Uncommitted Changes") {
                            perform(c.request, files: .includeUncommitted)
                        }
                        Button("Branch from Last Commit") {
                            perform(c.request, files: .lastCommit)
                        }
                    }
                    Button("Cancel", role: .cancel) {}
                }
            } message: {
                Text(dialogMessage)
            }
            .alert("Couldn't Fork", isPresented: Binding(get: { error != nil }, set: { if !$0 { error = nil } })) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(error ?? "")
            }
    }

    private var dialogTitle: String {
        if confirmation?.preview.hasCheckpoint == true {
            return "Fork from This Point"
        }
        return "Include Uncommitted Changes?"
    }

    private var dialogMessage: String {
        guard let c = confirmation else { return "" }
        let dirty = dirtySummary(c.preview)
        if c.preview.hasCheckpoint {
            if !dirty.isEmpty {
                return "Choose which workspace files the forked branch should start with. The session currently also has \(dirty)."
            }
            return "Choose whether to restore workspace files to this point or keep the current branch files."
        }
        let branch = c.preview.branch ?? "This session's branch"
        if c.request.cursorId != nil {
            return "\(branch) has \(dirty). Conversation context will branch from the chosen message."
        }
        return "\(branch) has \(dirty)."
    }

    private func dirtySummary(_ p: SessionForkPreviewModel) -> String {
        switch (p.uncommittedFiles, p.untrackedFiles) {
        case (0, 0): return ""
        case let (m, 0): return "\(m) uncommitted change\(m == 1 ? "" : "s")"
        case let (0, u): return "\(u) untracked file\(u == 1 ? "" : "s")"
        case let (m, u): return "\(m) uncommitted change\(m == 1 ? "" : "s") and \(u) untracked file\(u == 1 ? "" : "s")"
        }
    }

    private func start(_ req: ForkRequest) {
        Task {
            do {
                let preview = try await model.forkPreview(req.sessionId, cursorId: req.cursorId)
                if preview.hasDirtyFiles || preview.hasCheckpoint {
                    confirmation = ForkConfirmation(request: req, preview: preview)
                } else {
                    perform(req, files: .lastCommit)
                }
            } catch {
                self.error = userMessage(for: error)
            }
        }
    }

    private func perform(_ req: ForkRequest, files: ForkFilesMode) {
        confirmation = nil
        Task {
            do {
                let forked = try await model.fork(req.sessionId, cursorId: req.cursorId, files: files)
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                onForked(forked)
            } catch {
                self.error = userMessage(for: error)
            }
        }
    }
}

private struct ArchiveFlow: ViewModifier {
    @EnvironmentObject private var model: AppModel
    @Binding var candidate: SessionInfo?
    var onArchived: () -> Void
    @State private var error: String?

    func body(content: Content) -> some View {
        content
            .onChange(of: candidate) { _, s in
                guard let s else { return }
                candidate = nil
                archive(s)
            }
            .alert("Couldn't Archive", isPresented: Binding(get: { error != nil }, set: { if !$0 { error = nil } })) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(error ?? "")
            }
    }

    private func archive(_ s: SessionInfo) {
        Task {
            do {
                try await model.archive(s.sessionId)
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                onArchived()
            } catch {
                self.error = userMessage(for: error)
            }
        }
    }
}
