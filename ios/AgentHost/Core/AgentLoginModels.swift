import Foundation

// Signing an agent in from the phone (`agent.login_*`, protocol 17). The host
// runs the agent's own login command and hands over its sign-in page; the
// code the page ends with goes back to the host, which types it into the
// waiting command. Mirrors `crates/proto/src/login.rs`.

extension RPC {
    /// `{agent, profile_id?}`: returns the `AgentLoginModel` once its page is known.
    static let agentLoginStart = "agent.login_start"
    /// `{login_id, code}`.
    static let agentLoginCode = "agent.login_code"
    /// `{login_id}`.
    static let agentLoginCancel = "agent.login_cancel"
    /// A sign-in moved on: an `AgentLoginModel`.
    static let nAgentLoginChanged = "agent.login_changed"
    /// Hosts on this protocol version or newer can sign agents in.
    static let agentLoginProtocolVersion: UInt32 = 17
    /// `MAX_LOGIN_CODE`: the longest code, in bytes.
    static let maxLoginCode = 4096
}

enum AgentLoginStateName {
    static let starting = "starting"
    static let waiting = "waiting"
    static let checking = "checking"
    static let done = "done"
    static let failed = "failed"
    static let cancelled = "cancelled"

    static func isFinished(_ s: String) -> Bool {
        s == done || s == failed || s == cancelled
    }
}

struct AgentLoginModel: Codable, Hashable, Identifiable {
    var loginId: String
    var agent: String
    /// The agent's name for its default login, else a profile id.
    var profileId: String
    var state: String
    /// The page to sign in on.
    var url: String?
    /// The page ends with a code to send back.
    var wantsCode: Bool?
    /// What to paste back: `code` (absent) or `api_key` (protocol 25), and
    /// then `url` is the dashboard where you make one.
    var answer: String?
    /// Why it failed, in the agent's words.
    var message: String?
    var startedAt: Int64

    var id: String { loginId }
    /// The sign-in takes an API key (OpenCode), shown as a secret.
    var wantsKey: Bool { answer == "api_key" }

    enum CodingKeys: String, CodingKey {
        case loginId = "login_id"
        case agent
        case profileId = "profile_id"
        case state, url
        case wantsCode = "wants_code"
        case answer, message
        case startedAt = "started_at"
    }
}

/// Which login to sign in: one row of `host.info`'s agents, or a session's.
struct AgentLoginTarget: Identifiable, Hashable {
    var agent: String
    /// The agent's name for its default login, else a profile id.
    var profileId: String
    /// "Claude Code" or "Claude Code · Work".
    var label: String

    var id: String { "\(agent)/\(profileId)" }
}
