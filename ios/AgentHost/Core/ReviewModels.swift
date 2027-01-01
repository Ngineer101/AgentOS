import Foundation

// Spatial review pins (`review_pin.*`) and structured untrusted agent decisions
// (`decision.*`, protocol 37). Mirrors `crates/proto/src/review.rs`.

extension RPC {
    static let reviewPinList = "review_pin.list"
    static let reviewPinAdd = "review_pin.add"
    static let reviewPinUpdate = "review_pin.update"
    static let reviewPinRemove = "review_pin.remove"
    static let reviewPinApply = "review_pin.apply"
    static let messagePinList = "message_pin.list"
    static let messagePinAdd = "message_pin.add"
    static let messagePinUpdate = "message_pin.update"
    static let messagePinRemove = "message_pin.remove"
    static let decisionList = "decision.list"
    static let decisionAnswer = "decision.answer"

    static let nReviewPinChanged = "review_pin.changed"
    static let nMessagePinChanged = "message_pin.changed"
    static let nDecisionChanged = "decision.changed"

    /// Hosts on protocol 37 or newer support Hybrid spatial pins and agent decisions.
    static let hybridProtocolVersion: UInt32 = 37
    /// Hosts on protocol 39 or newer support synced session message/section pins
    /// and multi-select / multi-question agent decisions.
    static let messagePinProtocolVersion: UInt32 = 39
    static let maxReviewPinNote = 8 * 1024
    static let maxMessagePinTitle = 160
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

/// One sub-question inside a multi-question `AgentDecisionModel` (protocol 39).
struct DecisionQuestionModel: Codable, Identifiable, Hashable {
    var id: String
    var prompt: String
    var multiSelect: Bool? = nil
    var allowOther: Bool? = nil
    var options: [DecisionOptionModel]

    enum CodingKeys: String, CodingKey {
        case id, prompt, options
        case multiSelect = "multi_select"
        case allowOther = "allow_other"
    }
}

/// Answer payload for one sub-question in `decision.answer` (protocol 39).
struct DecisionQuestionAnswerModel: Codable, Hashable {
    var questionId: String
    var optionIds: [String]
    var other: String? = nil

    enum CodingKeys: String, CodingKey {
        case questionId = "question_id"
        case optionIds = "option_ids"
        case other
    }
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
    var multiSelect: Bool? = nil
    var allowOther: Bool? = nil
    var questions: [DecisionQuestionModel]? = nil

    var id: String { decisionId }

    enum CodingKeys: String, CodingKey {
        case decisionId = "decision_id"
        case sessionId = "session_id"
        case title, summary, options
        case createdAt = "created_at"
        case multiSelect = "multi_select"
        case allowOther = "allow_other"
        case questions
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

// MARK: - Session Message & Section Pins (protocol 39)

enum MessagePinKind: String, Codable, Hashable {
    case prompt
    case reply
    case section
    case decision

    var label: String {
        switch self {
        case .prompt: return "Prompt"
        case .reply: return "Reply"
        case .section: return "Section"
        case .decision: return "Choice"
        }
    }
}

struct MessagePinModel: Codable, Identifiable, Hashable {
    var pinId: String
    var sessionId: String
    var eventSeq: Int64
    var blockAnchor: String? = nil
    var kind: MessagePinKind
    var title: String
    var excerpt: String
    var createdAt: Int64
    var updatedAt: Int64

    var id: String { pinId }

    enum CodingKeys: String, CodingKey {
        case pinId = "pin_id"
        case sessionId = "session_id"
        case eventSeq = "event_seq"
        case blockAnchor = "block_anchor"
        case kind, title, excerpt
        case createdAt = "created_at"
        case updatedAt = "updated_at"
    }
}

struct MessagePinChangedModel: Codable, Hashable {
    var sessionId: String
    var pinId: String
    var pin: MessagePinModel? = nil
    var removed: Bool? = nil

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case pinId = "pin_id"
        case pin, removed
    }
}
