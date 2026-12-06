import Foundation

/// Workspace memory notebook (protocol 26): Brief + Topic Pages, background
/// consolidation, and a reversible changelog.
extension AppModel {
    var hostSupportsMemory: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.memoryProtocolVersion
    }

    func loadMemoryPages(_ workspaceId: String) async throws {
        guard hostSupportsMemory else {
            memoryPages[workspaceId] = nil
            memoryRevisions[workspaceId] = nil
            return
        }
        let res: MemoryPagesResultModel = try await call(RPC.memoryPages, ["workspace_id": workspaceId])
        memoryPages[workspaceId] = res
    }

    func loadMemoryRevisions(_ workspaceId: String, limit: Int = 50) async throws {
        guard hostSupportsMemory else { return }
        let list: [MemoryRevisionModel] = try await call(
            RPC.memoryRevisions,
            ["workspace_id": workspaceId, "limit": limit]
        )
        memoryRevisions[workspaceId] = list
    }

    func refreshMemories() async {
        for id in Array(memoryPages.keys) {
            try? await loadMemoryPages(id)
            if memoryRevisions[id] != nil {
                try? await loadMemoryRevisions(id)
            }
        }
    }

    func searchMemoryPages(_ workspaceId: String, query: String) async throws -> MemoryPagesResultModel {
        try await call(RPC.memoryPages, ["workspace_id": workspaceId, "query": query])
    }

    func applyMemoryChanged(_ data: Data) {
        guard let c = try? JSONDecoder().decode(MemoryChangedModel.self, from: data),
              memoryPages[c.workspaceId] != nil else { return }
        if let consolidating = c.consolidating {
            memoryPages[c.workspaceId]?.consolidating = consolidating
        }
        Task {
            try? await loadMemoryPages(c.workspaceId)
            if memoryRevisions[c.workspaceId] != nil || c.revisionId != nil {
                try? await loadMemoryRevisions(c.workspaceId)
            }
        }
    }

    @discardableResult
    func saveMemoryPage(
        workspaceId: String,
        slug: String,
        title: String,
        summary: String,
        body: String,
        expectedVersion: Int64? = nil
    ) async throws -> MemoryPageSaveResultModel {
        var params: [String: Any] = [
            "workspace_id": workspaceId,
            "slug": slug,
            "title": title,
            "summary": summary,
            "body": body,
        ]
        if let expectedVersion {
            params["expected_version"] = expectedVersion
        }
        let saved: MemoryPageSaveResultModel = try await call(RPC.memoryPageSave, params)
        try? await loadMemoryPages(workspaceId)
        if memoryRevisions[workspaceId] != nil {
            try? await loadMemoryRevisions(workspaceId)
        }
        return saved
    }

    func deleteMemoryPage(workspaceId: String, slug: String) async throws {
        let _: MemoryRevisionModel = try await call(
            RPC.memoryPageDelete,
            ["workspace_id": workspaceId, "slug": slug]
        )
        try? await loadMemoryPages(workspaceId)
        if memoryRevisions[workspaceId] != nil {
            try? await loadMemoryRevisions(workspaceId)
        }
    }

    func revertMemoryRevision(_ revisionId: String, workspaceId: String) async throws {
        let _: MemoryRevisionModel = try await call(RPC.memoryRevert, ["revision_id": revisionId])
        try? await loadMemoryPages(workspaceId)
        try? await loadMemoryRevisions(workspaceId)
    }

    @discardableResult
    func consolidateMemory(_ workspaceId: String) async throws -> MemoryConsolidateResultModel {
        let res: MemoryConsolidateResultModel = try await call(RPC.memoryConsolidate, ["workspace_id": workspaceId])
        if res.started {
            memoryPages[workspaceId]?.consolidating = true
        }
        return res
    }
}
