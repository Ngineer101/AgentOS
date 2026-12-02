import Foundation

// Workspace memory (`memory.*`, protocol 19): short facts about a project,
// each with why it holds, that every session in the workspace can use.
// Agents save them as they work; when a session ends the host asks its agent
// what was worth keeping, and those suggestions wait for the user here.
// Mirrors `crates/proto/src/memory.rs`.

extension RPC {
    /// `{workspace_id, query?, include_old?}`: newest first, or the best
    /// matches for `query`. Live ones only unless `include_old`.
    static let memoryList = "memory.list"
    /// `{workspace_id, text, why, kind, pinned?}`.
    static let memoryCreate = "memory.create"
    /// `{memory_id, text?, why?, kind?, pinned?}`: an edit in place.
    static let memoryUpdate = "memory.update"
    /// `{memory_id, retired}`: `retired: false` brings it back.
    static let memoryRetire = "memory.retire"
    /// `{memory_id}`: for good. What it replaced is live again.
    static let memoryDelete = "memory.delete"
    /// `{workspace_id}`: the open suggestions.
    static let memoryProposals = "memory.proposals"
    /// `{proposal_id, accept, text?, why?, kind?}`: returns the memory it
    /// made or changed (null when rejected).
    static let memoryResolve = "memory.resolve"
    /// `{workspace_id, memory_id?, memory?, removed?, proposals_changed?}`.
    static let nMemoryChanged = "memory.changed"
    /// Hosts on this protocol version or newer have workspace memory.
    static let memoryProtocolVersion: UInt32 = 19
    /// `MAX_MEMORY_TEXT`: the longest `text` or `why`, in characters.
    static let maxMemoryText = 1_000
}

/// What a memory is. Unknown kinds from a newer host read as facts.
enum MemoryKind: String, Codable, CaseIterable, Identifiable, Hashable {
    case decision
    case convention
    case gotcha
    case fact

    var id: String { rawValue }

    var label: String {
        switch self {
        case .decision: return "Decision"
        case .convention: return "Convention"
        case .gotcha: return "Gotcha"
        case .fact: return "Fact"
        }
    }

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = MemoryKind(rawValue: raw) ?? .fact
    }
}

struct MemoryModel: Codable, Identifiable, Hashable {
    var memoryId: String
    var workspaceId: String
    var text: String
    /// Why it holds; may be empty.
    var why: String = ""
    var kind: MemoryKind = .fact
    /// Always given to new sessions.
    var pinned: Bool = false
    /// `agent`, `proposal` or `user`.
    var source: String
    /// The session it came from.
    var sessionId: String? = nil
    /// The agent that saved or suggested it (`claude`, `codex`, …).
    var agent: String? = nil
    /// The memory that replaced it.
    var supersededBy: String? = nil
    /// When it was marked no longer true.
    var retiredAt: Int64? = nil
    var lastUsedAt: Int64? = nil
    var useCount: Int64 = 0
    var createdAt: Int64
    var updatedAt: Int64

    var id: String { memoryId }
    var isRetired: Bool { retiredAt != nil }
    var isSuperseded: Bool { supersededBy != nil }
    /// Neither replaced nor retired: what agents see.
    var isLive: Bool { !isRetired && !isSuperseded }

    /// Who it came from: "You", or the agent's name.
    var sourceLabel: String {
        if source == "user" { return "You" }
        if let agent, !agent.isEmpty { return agentDisplayName(agent) }
        return source == "proposal" ? "Suggested" : "An agent"
    }

    /// The host's order for the list: pinned first, then newest first.
    static func sorted(_ list: [MemoryModel]) -> [MemoryModel] {
        list.sorted { a, b in
            if a.pinned != b.pinned { return a.pinned }
            if a.createdAt != b.createdAt { return a.createdAt > b.createdAt }
            return a.memoryId < b.memoryId
        }
    }

    init(memoryId: String, workspaceId: String, text: String, why: String = "", kind: MemoryKind = .fact,
         pinned: Bool = false, source: String, sessionId: String? = nil, agent: String? = nil,
         supersededBy: String? = nil, retiredAt: Int64? = nil, lastUsedAt: Int64? = nil, useCount: Int64 = 0,
         createdAt: Int64, updatedAt: Int64) {
        self.memoryId = memoryId
        self.workspaceId = workspaceId
        self.text = text
        self.why = why
        self.kind = kind
        self.pinned = pinned
        self.source = source
        self.sessionId = sessionId
        self.agent = agent
        self.supersededBy = supersededBy
        self.retiredAt = retiredAt
        self.lastUsedAt = lastUsedAt
        self.useCount = useCount
        self.createdAt = createdAt
        self.updatedAt = updatedAt
    }

    /// The host leaves out `why`, `pinned` and `use_count` when they are
    /// empty, false or zero.
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        memoryId = try c.decode(String.self, forKey: .memoryId)
        workspaceId = try c.decode(String.self, forKey: .workspaceId)
        text = try c.decode(String.self, forKey: .text)
        why = try c.decodeIfPresent(String.self, forKey: .why) ?? ""
        kind = try c.decodeIfPresent(MemoryKind.self, forKey: .kind) ?? .fact
        pinned = try c.decodeIfPresent(Bool.self, forKey: .pinned) ?? false
        source = try c.decodeIfPresent(String.self, forKey: .source) ?? "agent"
        sessionId = try c.decodeIfPresent(String.self, forKey: .sessionId)
        agent = try c.decodeIfPresent(String.self, forKey: .agent)
        supersededBy = try c.decodeIfPresent(String.self, forKey: .supersededBy)
        retiredAt = try c.decodeIfPresent(Int64.self, forKey: .retiredAt)
        lastUsedAt = try c.decodeIfPresent(Int64.self, forKey: .lastUsedAt)
        useCount = try c.decodeIfPresent(Int64.self, forKey: .useCount) ?? 0
        createdAt = try c.decode(Int64.self, forKey: .createdAt)
        updatedAt = try c.decode(Int64.self, forKey: .updatedAt)
    }

    enum CodingKeys: String, CodingKey {
        case memoryId = "memory_id"
        case workspaceId = "workspace_id"
        case text, why, kind, pinned, source
        case sessionId = "session_id"
        case agent
        case supersededBy = "superseded_by"
        case retiredAt = "retired_at"
        case lastUsedAt = "last_used_at"
        case useCount = "use_count"
        case createdAt = "created_at"
        case updatedAt = "updated_at"
    }
}

/// A memory a session's agent suggested when the session ended. Nothing
/// changes until the user accepts it.
struct MemoryProposalModel: Codable, Identifiable, Hashable {
    var proposalId: String
    var workspaceId: String
    var sessionId: String
    /// The session's title when it was suggested.
    var sessionTitle: String? = nil
    /// `add`, `supersede` or `retire`.
    var action: String
    /// The memory it replaces or retires.
    var targetMemoryId: String? = nil
    /// For `add` and `supersede`: the new memory. For `retire`: why.
    var text: String = ""
    var why: String = ""
    var kind: MemoryKind = .fact
    var agent: String? = nil
    var createdAt: Int64

    var id: String { proposalId }
    var isRetire: Bool { action == "retire" }
    var isSupersede: Bool { action == "supersede" }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        proposalId = try c.decode(String.self, forKey: .proposalId)
        workspaceId = try c.decode(String.self, forKey: .workspaceId)
        sessionId = try c.decode(String.self, forKey: .sessionId)
        sessionTitle = try c.decodeIfPresent(String.self, forKey: .sessionTitle)
        action = try c.decode(String.self, forKey: .action)
        targetMemoryId = try c.decodeIfPresent(String.self, forKey: .targetMemoryId)
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        why = try c.decodeIfPresent(String.self, forKey: .why) ?? ""
        kind = try c.decodeIfPresent(MemoryKind.self, forKey: .kind) ?? .fact
        agent = try c.decodeIfPresent(String.self, forKey: .agent)
        createdAt = try c.decode(Int64.self, forKey: .createdAt)
    }

    enum CodingKeys: String, CodingKey {
        case proposalId = "proposal_id"
        case workspaceId = "workspace_id"
        case sessionId = "session_id"
        case sessionTitle = "session_title"
        case action
        case targetMemoryId = "target_memory_id"
        case text, why, kind, agent
        case createdAt = "created_at"
    }
}

struct MemoryChangedModel: Codable {
    var workspaceId: String
    var memoryId: String?
    var memory: MemoryModel?
    var removed: Bool?
    /// The workspace's open suggestions changed: fetch them again.
    var proposalsChanged: Bool?

    enum CodingKeys: String, CodingKey {
        case workspaceId = "workspace_id"
        case memoryId = "memory_id"
        case memory, removed
        case proposalsChanged = "proposals_changed"
    }
}
