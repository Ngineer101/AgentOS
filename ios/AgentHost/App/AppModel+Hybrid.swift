import Foundation

/// Unified Hybrid collaboration (protocol 37): cross-device spatial review pins
/// (`review_pin.*`) and structured untrusted agent decisions (`decision.*`).
extension AppModel {
    var hostSupportsHybrid: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.hybridProtocolVersion
    }

    func pins(for sessionId: String) -> [ReviewPinModel] {
        reviewPins[sessionId] ?? []
    }

    func queuedPinCount(for sessionId: String) -> Int {
        pins(for: sessionId).filter { $0.status == .queued }.count
    }

    /// `decision.list` across all sessions.
    func refreshDecisions() async {
        guard hostSupportsHybrid else {
            pendingDecisions = []
            return
        }
        #if DEBUG
        if isDemo { return }
        #endif
        if let list: [AgentDecisionModel] = try? await call(RPC.decisionList, [:]) {
            pendingDecisions = list.sorted { $0.createdAt < $1.createdAt }
        }
    }

    /// `review_pin.list` for one session.
    func loadReviewPins(sessionId: String) async {
        guard hostSupportsHybrid else { return }
        #if DEBUG
        if isDemo { return }
        #endif
        if let list: [ReviewPinModel] = try? await call(RPC.reviewPinList, ["session_id": sessionId]) {
            reviewPins[sessionId] = list
        }
    }

    /// `review_pin.add`.
    @discardableResult
    func addReviewPin(
        sessionId: String,
        path: String,
        startLine: UInt32 = 0,
        endLine: UInt32 = 0,
        snippet: String? = nil,
        note: String
    ) async throws -> ReviewPinModel {
        let trimmedNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedPath.isEmpty, !trimmedNote.isEmpty else {
            throw ComposerError(message: "Both a file path and directive are required.")
        }
        #if DEBUG
        if isDemo {
            let now = Int64(Date().timeIntervalSince1970 * 1000)
            let pin = ReviewPinModel(
                pinId: "pin-\(UUID().uuidString.prefix(8).lowercased())",
                sessionId: sessionId,
                path: trimmedPath,
                startLine: startLine,
                endLine: max(startLine, endLine),
                snippet: snippet,
                note: trimmedNote,
                status: .queued,
                appliedSeq: nil,
                createdAt: now,
                updatedAt: now
            )
            upsertReviewPin(pin)
            return pin
        }
        #endif
        var args: [String: Any] = [
            "session_id": sessionId,
            "path": trimmedPath,
            "start_line": Int(startLine),
            "end_line": Int(max(startLine, endLine)),
            "note": trimmedNote,
        ]
        if let snippet, !snippet.isEmpty { args["snippet"] = snippet }
        let saved: ReviewPinModel = try await call(RPC.reviewPinAdd, args)
        upsertReviewPin(saved)
        return saved
    }

    /// `review_pin.remove`.
    func removeReviewPin(sessionId: String, pinId: String) async {
        reviewPins[sessionId]?.removeAll { $0.pinId == pinId }
        #if DEBUG
        if isDemo { return }
        #endif
        let _: JSONValue? = try? await call(RPC.reviewPinRemove, ["pin_id": pinId])
    }

    /// `review_pin.apply`: compiles queued pins into one structured prompt turn.
    func applyReviewPins(sessionId: String, extraNote: String? = nil) async throws {
        let queuedIds = pins(for: sessionId).filter { $0.status == .queued }.map(\.pinId)
        guard !queuedIds.isEmpty else { return }
        #if DEBUG
        if isDemo {
            var list = pins(for: sessionId)
            for idx in list.indices where queuedIds.contains(list[idx].pinId) {
                list[idx].status = .applying
            }
            reviewPins[sessionId] = list
            return
        }
        #endif
        var args: [String: Any] = [
            "session_id": sessionId,
            "pin_ids": queuedIds,
        ]
        if let extraNote, !extraNote.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            args["extra_note"] = extraNote
        }
        let _: ReviewPinApplyResultModel = try await call(RPC.reviewPinApply, args)
        await loadReviewPins(sessionId: sessionId)
    }

    /// `decision.answer`: responds to an untrusted structured choice (`agenthost__ask_decision`).
    func answerDecision(
        decisionId: String,
        optionId: String?,
        note: String? = nil,
        deferChoice: Bool = false
    ) async throws {
        pendingDecisions.removeAll { $0.decisionId == decisionId }
        #if DEBUG
        if isDemo { return }
        #endif
        var args: [String: Any] = [
            "decision_id": decisionId,
            "defer": deferChoice,
        ]
        if let optionId { args["option_id"] = optionId }
        if let note, !note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            args["note"] = note
        }
        let _: JSONValue = try await call(RPC.decisionAnswer, args)
    }

    func applyReviewPinChanged(_ data: Data) {
        guard let ch = try? JSONDecoder().decode(ReviewPinChangedModel.self, from: data) else { return }
        if ch.removed == true {
            reviewPins[ch.sessionId]?.removeAll { $0.pinId == ch.pinId }
        } else if let pin = ch.pin {
            upsertReviewPin(pin)
        }
    }

    func applyDecisionChanged(_ data: Data) {
        guard let ch = try? JSONDecoder().decode(DecisionChangedModel.self, from: data) else { return }
        if ch.resolved == true {
            pendingDecisions.removeAll { $0.decisionId == ch.decisionId }
        } else if let dec = ch.decision {
            if let i = pendingDecisions.firstIndex(where: { $0.decisionId == dec.decisionId }) {
                pendingDecisions[i] = dec
            } else {
                pendingDecisions.append(dec)
            }
            pendingDecisions.sort { $0.createdAt < $1.createdAt }
        }
    }

    private func upsertReviewPin(_ pin: ReviewPinModel) {
        var list = reviewPins[pin.sessionId] ?? []
        if let i = list.firstIndex(where: { $0.pinId == pin.pinId }) {
            list[i] = pin
        } else {
            list.append(pin)
        }
        list.sort { a, b in
            let ra = a.status == .queued ? 0 : (a.status == .applying ? 1 : 2)
            let rb = b.status == .queued ? 0 : (b.status == .applying ? 1 : 2)
            if ra != rb { return ra < rb }
            return a.createdAt < b.createdAt
        }
        reviewPins[pin.sessionId] = list
    }
}
