import Foundation

/// Signing an agent in from the phone (protocol 17): see `AgentLoginModels`.
extension AppModel {
    var hostSupportsAgentLogin: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.agentLoginProtocolVersion
    }

    /// Whether this login can be signed in from here.
    func canSignIn(agent: String, profileId: String?) -> Bool {
        guard hostSupportsAgentLogin else { return false }
        let id = profileId ?? agent
        return hostInfo?.agents.first { $0.agent == agent && $0.id == id }?.signIn == true
    }

    /// The login a session runs as, when it can be signed in from here.
    func signInTarget(for session: SessionInfo?) -> AgentLoginTarget? {
        guard let s = session, canSignIn(agent: s.agent, profileId: s.profileId) else { return nil }
        let id = s.profileId ?? s.agent
        let label = hostInfo?.agents.first { $0.agent == s.agent && $0.id == id }?.label ?? s.agent
        return AgentLoginTarget(agent: s.agent, profileId: id, label: label)
    }

    /// `agent.login_start`: the sign-in, with its page. One that is already
    /// waiting for this login is returned as it is.
    func startAgentLogin(_ target: AgentLoginTarget) async throws -> AgentLoginModel {
        #if DEBUG
        if isDemo {
            let key = target.agent == "opencode"
            let l = AgentLoginModel(loginId: "login-demo", agent: target.agent, profileId: target.profileId,
                                    state: AgentLoginStateName.waiting,
                                    url: key ? "https://opencode.ai/auth" : "https://claude.ai/login",
                                    wantsCode: true, answer: key ? "api_key" : nil,
                                    startedAt: Int64(Date().timeIntervalSince1970 * 1000))
            agentLogin = l
            return l
        }
        #endif
        let l: AgentLoginModel = try await call(RPC.agentLoginStart, ["agent": target.agent, "profile_id": target.profileId])
        agentLogin = l
        return l
    }

    /// `agent.login_code`: the code the page showed.
    func sendAgentLoginCode(_ loginId: String, code: String) async throws -> AgentLoginModel {
        #if DEBUG
        if isDemo, var l = agentLogin {
            l.state = AgentLoginStateName.done
            agentLogin = l
            return l
        }
        #endif
        let l: AgentLoginModel = try await call(RPC.agentLoginCode, ["login_id": loginId, "code": code])
        // `agent.login_changed` may have arrived first with the end of it.
        if agentLogin?.loginId != l.loginId || !AgentLoginStateName.isFinished(agentLogin?.state ?? "") {
            agentLogin = l
        }
        return l
    }

    /// `agent.login_cancel`, quietly: the sheet is going away.
    func cancelAgentLogin(_ loginId: String) {
        #if DEBUG
        if isDemo { return }
        #endif
        Task { try? await send(RPC.agentLoginCancel, ["login_id": loginId]) }
    }

    /// `agent.login_changed`. A finished sign-in changes what `host.info`
    /// says about the agent.
    func applyAgentLoginChanged(_ data: Data) {
        guard let l = try? JSONDecoder().decode(AgentLoginModel.self, from: data) else { return }
        agentLogin = l
        if l.state == AgentLoginStateName.done {
            Task { await refreshHostInfo() }
        }
    }
}
