import Foundation

/// Workspace memory (protocol 19): short facts about a project that every
/// session in the workspace can use, and the suggestions sessions leave when
/// they end. A phone may do everything with them, as with notes: a memory
/// only reaches an agent as text at the start of a session or from a search.
extension AppModel {
    var hostSupportsMemory: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.memoryProtocolVersion
    }

    /// A loaded memory, in any workspace.
    func memory(_ id: String) -> MemoryModel? {
        for list in memories.values {
            if let m = list.first(where: { $0.memoryId == id }) { return m }
        }
        return nil
    }

    /// `memory.list` (old ones too; the screen hides them unless asked) and
    /// `memory.proposals`. Throws, for the screen to show why.
    func loadMemories(_ workspaceId: String) async throws {
        guard hostSupportsMemory else {
            memories[workspaceId] = nil
            memoryProposals[workspaceId] = nil
            return
        }
        let list: [MemoryModel] = try await call(RPC.memoryList, ["workspace_id": workspaceId, "include_old": true])
        memories[workspaceId] = MemoryModel.sorted(list)
        try await loadMemoryProposals(workspaceId)
    }

    func loadMemoryProposals(_ workspaceId: String) async throws {
        let list: [MemoryProposalModel] = try await call(RPC.memoryProposals, ["workspace_id": workspaceId])
        memoryProposals[workspaceId] = list.sorted { $0.createdAt > $1.createdAt }
    }

    /// Every loaded workspace's memories, quietly (after reconnecting).
    func refreshMemories() async {
        for id in Array(memories.keys) {
            try? await loadMemories(id)
        }
    }

    /// `memory.list` with a query: the host's best matches, best first.
    func searchMemories(_ workspaceId: String, query: String, includeOld: Bool) async throws -> [MemoryModel] {
        var params: [String: Any] = ["workspace_id": workspaceId, "query": query]
        if includeOld { params["include_old"] = true }
        let list: [MemoryModel] = try await call(RPC.memoryList, params)
        for m in list { upsertMemory(m) }
        return list
    }

    /// `memory.changed`. Ignored for workspaces not loaded.
    func applyMemoryChanged(_ data: Data) {
        guard let c = try? JSONDecoder().decode(MemoryChangedModel.self, from: data),
              memories[c.workspaceId] != nil else { return }
        if c.removed == true, let id = c.memoryId {
            memories[c.workspaceId]?.removeAll { $0.memoryId == id }
        } else if let m = c.memory {
            upsertMemory(m)
        }
        if c.proposalsChanged == true {
            Task { try? await loadMemoryProposals(c.workspaceId) }
        }
    }

    func upsertMemory(_ m: MemoryModel) {
        guard var list = memories[m.workspaceId] else { return }
        if let i = list.firstIndex(where: { $0.memoryId == m.memoryId }) {
            list[i] = m
        } else {
            list.append(m)
        }
        memories[m.workspaceId] = MemoryModel.sorted(list)
    }

    /// A field as the host stores it: trimmed and not too long.
    func checkMemoryField(_ text: String, name: String, required: Bool) throws -> String {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if required && t.isEmpty {
            throw ComposerError(message: "A memory needs some text.")
        }
        if t.count > RPC.maxMemoryText {
            throw ComposerError(message: "\(name) has at most \(RPC.maxMemoryText) characters. Keep a memory to one fact.")
        }
        return t
    }

    /// `memory.create`.
    @discardableResult
    func createMemory(workspaceId: String, text: String, why: String, kind: MemoryKind, pinned: Bool) async throws -> MemoryModel {
        let t = try checkMemoryField(text, name: "A memory", required: true)
        let w = try checkMemoryField(why, name: "Why", required: false)
        let m: MemoryModel = try await call(RPC.memoryCreate, [
            "workspace_id": workspaceId, "text": t, "why": w, "kind": kind.rawValue, "pinned": pinned,
        ])
        upsertMemory(m)
        return m
    }

    /// `memory.update`: an edit in place.
    @discardableResult
    func updateMemory(_ id: String, text: String, why: String, kind: MemoryKind, pinned: Bool) async throws -> MemoryModel {
        let t = try checkMemoryField(text, name: "A memory", required: true)
        let w = try checkMemoryField(why, name: "Why", required: false)
        let m: MemoryModel = try await call(RPC.memoryUpdate, [
            "memory_id": id, "text": t, "why": w, "kind": kind.rawValue, "pinned": pinned,
        ])
        upsertMemory(m)
        return m
    }

    /// Pin or unpin. Shown at once; put back if the host refuses.
    func setMemoryPinned(_ id: String, _ pinned: Bool) async throws {
        guard let before = memory(id) else { return }
        var m = before
        m.pinned = pinned
        upsertMemory(m)
        do {
            let saved: MemoryModel = try await call(RPC.memoryUpdate, ["memory_id": id, "pinned": pinned])
            upsertMemory(saved)
        } catch {
            upsertMemory(before)
            throw error
        }
    }

    /// Retire a memory (no longer true), or bring it back. Shown at once;
    /// put back if the host refuses.
    func setMemoryRetired(_ id: String, _ retired: Bool) async throws {
        guard let before = memory(id) else { return }
        var m = before
        m.retiredAt = retired ? (m.retiredAt ?? Int64(Date().timeIntervalSince1970 * 1000)) : nil
        upsertMemory(m)
        do {
            let saved: MemoryModel = try await call(RPC.memoryRetire, ["memory_id": id, "retired": retired])
            upsertMemory(saved)
        } catch {
            upsertMemory(before)
            throw error
        }
    }

    /// `memory.delete`, for good. What it replaced comes back (the host
    /// sends those in `memory.changed`).
    func deleteMemory(_ id: String) async throws {
        guard let m = memory(id) else { return }
        try await send(RPC.memoryDelete, ["memory_id": id])
        memories[m.workspaceId]?.removeAll { $0.memoryId == id }
    }

    /// `memory.resolve`: accept a suggestion (with edits: only the fields
    /// given change), or reject it.
    func resolveProposal(_ p: MemoryProposalModel, accept: Bool,
                         text: String? = nil, why: String? = nil, kind: MemoryKind? = nil) async throws {
        var params: [String: Any] = ["proposal_id": p.proposalId, "accept": accept]
        if accept {
            if let text { params["text"] = try checkMemoryField(text, name: "A memory", required: !p.isRetire) }
            if let why { params["why"] = try checkMemoryField(why, name: "Why", required: false) }
            if let kind { params["kind"] = kind.rawValue }
        }
        let made: MemoryModel? = try await call(RPC.memoryResolve, params)
        memoryProposals[p.workspaceId]?.removeAll { $0.proposalId == p.proposalId }
        if let made { upsertMemory(made) }
    }
}
