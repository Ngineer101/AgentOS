import Foundation

// Spatial review pins (`review_pin.*`) and structured untrusted agent decisions
// (`decision.*`, protocol 37). Mirrors `crates/proto/src/review.rs`.

extension RPC {
    static let reviewPinList = "review_pin.list"
    static let reviewPinAdd = "review_pin.add"
    static let reviewPinUpdate = "review_pin.update"
    static let reviewPinRemove = "review_pin.remove"
    static let reviewPinApply = "review_pin.apply"
    static let decisionList = "decision.list"
    static let decisionAnswer = "decision.answer"

    static let nReviewPinChanged = "review_pin.changed"
    static let nDecisionChanged = "decision.changed"

    /// Hosts on protocol 37 or newer support Hybrid spatial pins and agent decisions.
    static let hybridProtocolVersion: UInt32 = 37
    static let maxReviewPinNote = 8 * 1024
}

enum ReviewPinStatus: String, Codable, Hashable {
    case queued
    case applying
    case applied
}

struct ReviewPinModel: Codable, Identifiable, Hashable {
    var pinId: String
    var sessionId: String
    var path: String
    var startLine: UInt32
    var endLine: UInt32
    var snippet: String? = nil
    var note: String
    var status: ReviewPinStatus
    var appliedSeq: Int64? = nil
    var createdAt: Int64
    var updatedAt: Int64

    var id: String { pinId }

    var locationLabel: String {
        if startLine == 0 { return path }
        if endLine <= startLine { return "\(path):\(startLine)" }
        return "\(path):\(startLine)-\(endLine)"
    }

    enum CodingKeys: String, CodingKey {
        case pinId = "pin_id"
        case sessionId = "session_id"
        case path
        case startLine = "start_line"
        case endLine = "end_line"
        case snippet, note, status
        case appliedSeq = "applied_seq"
        case createdAt = "created_at"
        case updatedAt = "updated_at"
    }
}

struct ReviewPinChangedModel: Codable, Hashable {
    var sessionId: String
    var pinId: String
    var pin: ReviewPinModel? = nil
    var removed: Bool? = nil

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case pinId = "pin_id"
        case pin, removed
    }
}

struct ReviewPinApplyResultModel: Codable {
    var prompt: PromptResultModel
    var pinIds: [String]

    enum CodingKeys: String, CodingKey {
        case prompt
        case pinIds = "pin_ids"
    }
}

struct DecisionOptionModel: Codable, Identifiable, Hashable {
    var id: String
    var label: String
    var summary: String? = nil
    var impact: [String]? = nil
    var recommended: Bool? = nil
    var files: [String]? = nil
}

/// Untrusted choice surfaced by a sandboxed agent (`agenthost__ask_decision`).
/// Distinct from `PendingApprovalModel`: carries zero host privileges.
struct AgentDecisionModel: Codable, Identifiable, Hashable {
    var decisionId: String
    var sessionId: String
    var title: String
    var summary: String
    var options: [DecisionOptionModel]
    var createdAt: Int64

    var id: String { decisionId }

    enum CodingKeys: String, CodingKey {
        case decisionId = "decision_id"
        case sessionId = "session_id"
        case title, summary, options
        case createdAt = "created_at"
    }
}

struct DecisionChangedModel: Codable, Hashable {
    var sessionId: String
    var decisionId: String
    var decision: AgentDecisionModel? = nil
    var resolved: Bool? = nil

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case decisionId = "decision_id"
        case decision, resolved
    }
}
