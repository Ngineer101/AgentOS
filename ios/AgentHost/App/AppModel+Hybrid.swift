import Foundation

private struct SessionChangesWire: Decodable {
    var branch: String
    var against: String?
    var patch: String
    var truncated: Bool?
}

private struct SessionFilesWire: Decodable {
    var files: [String]
    var truncated: Bool?
}

private struct SessionFileReadWire: Decodable {
    var path: String
    var size: UInt64
    var text: String?
    var truncated: Bool?
    var mime: String?
}

/// Cross-device review comments (`review_pin.*`), structured agent choices
/// (`decision.*`, protocol 37), and in-session diff/file inspection (`session.changes`,
/// `session.files`, `session.file_read`, protocol 11).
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

    /// Fetch and parse a worktree session's unified diff (`session.changes`) off the main thread.
    func fetchSessionChanges(sessionId: String) async throws -> SessionChangesData {
        #if DEBUG
        if isDemo {
            let demoPatch = """
            diff --git a/ios/Sync/EventStore.swift b/ios/Sync/EventStore.swift
            --- a/ios/Sync/EventStore.swift
            +++ b/ios/Sync/EventStore.swift
            @@ -40,6 +40,8 @@ final class EventStore {
                 func merge(_ incoming: Snapshot) {
                     guard incoming.lastSeq >= current.lastSeq else { return }
            -        current.events = incoming.events
            +        let delta = incoming.events.filter { $0.seq > current.lastSeq }
            +        current.events.append(contentsOf: delta)
                     current.lastSeq = incoming.lastSeq
                 }
             }
            """
            return SessionChangesData(
                branch: "fix/sync-deltas",
                against: "origin/main",
                files: DiffParser.parseUnifiedDiff(demoPatch),
                truncated: false
            )
        }
        #endif
        let wire: SessionChangesWire = try await call("session.changes", ["session_id": sessionId])
        let patch = wire.patch
        let parsedFiles = await Task.detached(priority: .userInitiated) {
            DiffParser.parseUnifiedDiff(patch)
        }.value
        return SessionChangesData(
            branch: wire.branch,
            against: wire.against,
            files: parsedFiles,
            truncated: wire.truncated ?? false
        )
    }

    /// List workspace files (`session.files`), filtering out core dumps and ordering
    /// regular source files ahead of hidden dotfiles off the main thread.
    func fetchSessionFiles(sessionId: String) async throws -> [String] {
        #if DEBUG
        if isDemo {
            return ["ios/Sync/EventStore.swift", "crates/relay/src/noise.rs", "README.md"]
        }
        #endif
        let wire: SessionFilesWire = try await call("session.files", ["session_id": sessionId])
        let rawFiles = wire.files
        return await Task.detached(priority: .userInitiated) {
            let cleaned = rawFiles.filter { path in
                let name = (path as NSString).lastPathComponent
                // Skip Linux core dump files like `core.1254`.
                if name.hasPrefix("core."), name.dropFirst(5).allSatisfy(\.isNumber) {
                    return false
                }
                return true
            }
            return cleaned.sorted { a, b in
                let aHidden = a.hasPrefix(".") || a.contains("/.")
                let bHidden = b.hasPrefix(".") || b.contains("/.")
                if aHidden != bHidden { return !aHidden }
                return a.localizedStandardCompare(b) == .orderedAscending
            }
        }.value
    }

    /// Read one file's text (`session.file_read`) and prepare its lines off the main thread
    /// so users can tap lines to comment without stalling scroll.
    func fetchSessionFile(sessionId: String, path: String) async throws -> SessionFileContent {
        #if DEBUG
        if isDemo {
            let sample = [
                "import Foundation",
                "",
                "final class EventStore {",
                "    var events: [Event] = []",
                "    var lastSeq: Int64 = 0",
                "}",
            ]
            return SessionFileContent(path: path, size: 128, lines: sample, binary: false, truncated: false)
        }
        #endif
        let wire: SessionFileReadWire = try await call("session.file_read", [
            "session_id": sessionId,
            "path": path,
        ])
        guard let text = wire.text else {
            return SessionFileContent(path: wire.path, size: wire.size, lines: [], binary: true, truncated: wire.truncated ?? false)
        }
        let prepared = await Task.detached(priority: .userInitiated) {
            DiffParser.parseFileLines(text)
        }.value
        return SessionFileContent(
            path: wire.path,
            size: wire.size,
            lines: prepared.rawLines,
            displayLines: prepared.displayLines,
            lineIsASCII: prepared.lineIsASCII,
            lineColumnCounts: prepared.lineColumnCounts,
            maxLineColumns: prepared.maxLineColumns,
            widestLineText: prepared.widestLineText,
            binary: false,
            truncated: wire.truncated ?? false
        )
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
            throw ComposerError(message: "Enter a review comment first.")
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

    /// `review_pin.apply`: compiles queued review comments into one structured prompt turn.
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

    /// `decision.answer`: responds to a structured agent choice (`agenthost__ask_decision`),
    /// supporting single-select, multi-select (`optionIds`), custom "Other", and multi-question
    /// (`answers`) cards (protocol 37/39).
    func answerDecision(
        decisionId: String,
        optionId: String?,
        optionIds: [String]? = nil,
        answers: [DecisionQuestionAnswerModel]? = nil,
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
        if let optionIds, !optionIds.isEmpty { args["option_ids"] = optionIds }
        if let answers, !answers.isEmpty {
            args["answers"] = answers.map { a -> [String: Any] in
                var dict: [String: Any] = [
                    "question_id": a.questionId,
                    "option_ids": a.optionIds,
                ]
                if let other = a.other?.trimmingCharacters(in: .whitespacesAndNewlines), !other.isEmpty {
                    dict["other"] = other
                }
                return dict
            }
        }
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
