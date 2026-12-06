import Foundation

// Workspace memory (`memory.*`, protocol 27): a living Markdown notebook of
// timeless project knowledge (one short Brief plus Topic Pages) shared across
// all agents in a workspace, with auto-consolidation and a reversible changelog.
// Mirrors `crates/proto/src/memory.rs`.

extension RPC {
    static let memoryPages = "memory.pages"
    static let memoryPageSave = "memory.page_save"
    static let memoryPageDelete = "memory.page_delete"
    static let memoryRevisions = "memory.revisions"
    static let memoryRevert = "memory.revert"
    static let memoryConsolidate = "memory.consolidate"
    static let nMemoryChanged = "memory.changed"

    /// Hosts on this protocol version or newer support the memory notebook.
    static let memoryProtocolVersion: UInt32 = 27
    static let briefSlug = "brief"
    static let maxBriefText = 3_500
    static let maxTopicText = 6_000
    static let maxPageTitle = 120
    static let maxPageSummary = 160
    static let maxTopicsPerWorkspace = 15
    static let consolidateThreshold = 5
}

enum MemoryActor: String, Codable, Hashable {
    case user
    case agent
    case consolidation

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = MemoryActor(rawValue: raw) ?? .user
    }
}

struct MemoryPageModel: Codable, Identifiable, Hashable {
    var pageId: String
    var workspaceId: String
    var slug: String
    var title: String
    var summary: String = ""
    var body: String = ""
    var version: Int64 = 1
    var updatedBy: MemoryActor = .user
    var agent: String? = nil
    var createdAt: Int64
    var updatedAt: Int64

    var id: String { pageId }
    var isBrief: Bool { slug == RPC.briefSlug }

    var actorLabel: String {
        switch updatedBy {
        case .user: return "You"
        case .agent:
            if let agent, !agent.isEmpty { return agentDisplayName(agent) }
            return "An agent"
        case .consolidation:
            if let agent, !agent.isEmpty { return "Consolidated · \(agentDisplayName(agent))" }
            return "Consolidated"
        }
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        pageId = try c.decode(String.self, forKey: .pageId)
        workspaceId = try c.decode(String.self, forKey: .workspaceId)
        slug = try c.decode(String.self, forKey: .slug)
        title = try c.decode(String.self, forKey: .title)
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
        body = try c.decodeIfPresent(String.self, forKey: .body) ?? ""
        version = try c.decodeIfPresent(Int64.self, forKey: .version) ?? 1
        updatedBy = try c.decodeIfPresent(MemoryActor.self, forKey: .updatedBy) ?? .user
        agent = try c.decodeIfPresent(String.self, forKey: .agent)
        createdAt = try c.decode(Int64.self, forKey: .createdAt)
        updatedAt = try c.decode(Int64.self, forKey: .updatedAt)
    }

    enum CodingKeys: String, CodingKey {
        case pageId = "page_id"
        case workspaceId = "workspace_id"
        case slug, title, summary, body, version
        case updatedBy = "updated_by"
        case agent
        case createdAt = "created_at"
        case updatedAt = "updated_at"
    }
}

struct MemoryPagesResultModel: Codable, Hashable {
    var brief: MemoryPageModel? = nil
    var topics: [MemoryPageModel] = []
    var pendingSessions: Int = 0
    var consolidating: Bool = false
    var lastConsolidatedAt: Int64? = nil
    var lastError: String? = nil

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        brief = try c.decodeIfPresent(MemoryPageModel.self, forKey: .brief)
        topics = try c.decodeIfPresent([MemoryPageModel].self, forKey: .topics) ?? []
        pendingSessions = try c.decodeIfPresent(Int.self, forKey: .pendingSessions) ?? 0
        consolidating = try c.decodeIfPresent(Bool.self, forKey: .consolidating) ?? false
        lastConsolidatedAt = try c.decodeIfPresent(Int64.self, forKey: .lastConsolidatedAt)
        lastError = try c.decodeIfPresent(String.self, forKey: .lastError)
    }

    enum CodingKeys: String, CodingKey {
        case brief, topics
        case pendingSessions = "pending_sessions"
        case consolidating
        case lastConsolidatedAt = "last_consolidated_at"
        case lastError = "last_error"
    }
}

struct MemoryPageSnapshotModel: Codable, Hashable {
    var title: String
    var summary: String = ""
    var body: String = ""

    enum CodingKeys: String, CodingKey {
        case title, summary, body
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        title = try c.decode(String.self, forKey: .title)
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
        body = try c.decodeIfPresent(String.self, forKey: .body) ?? ""
    }
}

struct MemoryPageChangeModel: Codable, Hashable, Identifiable {
    var slug: String
    /// `created`, `updated`, or `deleted`.
    var action: String
    var before: MemoryPageSnapshotModel? = nil
    var after: MemoryPageSnapshotModel? = nil

    var id: String { "\(action):\(slug)" }
}

struct MemoryRevisionModel: Codable, Identifiable, Hashable {
    var revisionId: String
    var workspaceId: String
    var actor: MemoryActor
    var agent: String? = nil
    var summary: String = ""
    var sourceSessionIds: [String] = []
    var changes: [MemoryPageChangeModel] = []
    var revertedBy: String? = nil
    var reverts: String? = nil
    var createdAt: Int64

    var id: String { revisionId }
    var isReverted: Bool { revertedBy != nil }

    var actorLabel: String {
        switch actor {
        case .user: return "You"
        case .agent:
            if let agent, !agent.isEmpty { return agentDisplayName(agent) }
            return "An agent"
        case .consolidation:
            let n = sourceSessionIds.count
            let base = n > 0 ? "Consolidated \(n) \(n == 1 ? "session" : "sessions")" : "Consolidated"
            if let agent, !agent.isEmpty { return "\(base) · \(agentDisplayName(agent))" }
            return base
        }
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        revisionId = try c.decode(String.self, forKey: .revisionId)
        workspaceId = try c.decode(String.self, forKey: .workspaceId)
        actor = try c.decodeIfPresent(MemoryActor.self, forKey: .actor) ?? .user
        agent = try c.decodeIfPresent(String.self, forKey: .agent)
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
        sourceSessionIds = try c.decodeIfPresent([String].self, forKey: .sourceSessionIds) ?? []
        changes = try c.decodeIfPresent([MemoryPageChangeModel].self, forKey: .changes) ?? []
        revertedBy = try c.decodeIfPresent(String.self, forKey: .revertedBy)
        reverts = try c.decodeIfPresent(String.self, forKey: .reverts)
        createdAt = try c.decode(Int64.self, forKey: .createdAt)
    }

    enum CodingKeys: String, CodingKey {
        case revisionId = "revision_id"
        case workspaceId = "workspace_id"
        case actor, agent, summary
        case sourceSessionIds = "source_session_ids"
        case changes
        case revertedBy = "reverted_by"
        case reverts
        case createdAt = "created_at"
    }
}

struct MemoryPageSaveResultModel: Codable {
    var page: MemoryPageModel
    var revision: MemoryRevisionModel
}

struct MemoryConsolidateResultModel: Codable {
    var started: Bool
    var pendingSessions: Int

    enum CodingKeys: String, CodingKey {
        case started
        case pendingSessions = "pending_sessions"
    }
}

struct MemoryChangedModel: Codable {
    var workspaceId: String
    var revisionId: String? = nil
    var consolidating: Bool? = nil

    enum CodingKeys: String, CodingKey {
        case workspaceId = "workspace_id"
        case revisionId = "revision_id"
        case consolidating
    }
}
