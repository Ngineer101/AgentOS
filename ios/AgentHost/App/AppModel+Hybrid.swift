import Foundation

// MARK: - Parsed git diff & file models for in-session Changes / PR Review

struct ParsedDiffLine: Identifiable, Hashable {
    enum Kind: Hashable {
        case hunk
        case context
        case added
        case removed
    }

    let id: Int
    let kind: Kind
    let oldLine: Int?
    let newLine: Int?
    let text: String

    /// The line number to anchor a review comment to (prefers the new-file line number).
    var commentLine: UInt32 {
        UInt32(max(0, newLine ?? oldLine ?? 0))
    }
}

struct ParsedDiffFile: Identifiable, Hashable {
    let path: String
    let added: Int
    let removed: Int
    let lines: [ParsedDiffLine]

    var id: String { path }
    var fileName: String { (path as NSString).lastPathComponent }
    var directory: String {
        let dir = (path as NSString).deletingLastPathComponent
        return dir.isEmpty || dir == "." ? "" : dir
    }
}

struct SessionChangesData: Hashable {
    let branch: String
    let against: String?
    let files: [ParsedDiffFile]
    let truncated: Bool
}

struct SessionFileContent: Hashable {
    let path: String
    let size: UInt64
    let lines: [String]
    let binary: Bool
    let truncated: Bool
}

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

    /// Fetch and parse a worktree session's unified diff (`session.changes`).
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
                files: Self.parseUnifiedDiff(demoPatch),
                truncated: false
            )
        }
        #endif
        let wire: SessionChangesWire = try await call("session.changes", ["session_id": sessionId])
        return SessionChangesData(
            branch: wire.branch,
            against: wire.against,
            files: Self.parseUnifiedDiff(wire.patch),
            truncated: wire.truncated ?? false
        )
    }

    /// List workspace files (`session.files`), filtering out core dumps and ordering
    /// regular source files ahead of hidden dotfiles.
    func fetchSessionFiles(sessionId: String) async throws -> [String] {
        #if DEBUG
        if isDemo {
            return ["ios/Sync/EventStore.swift", "crates/relay/src/noise.rs", "README.md"]
        }
        #endif
        let wire: SessionFilesWire = try await call("session.files", ["session_id": sessionId])
        let cleaned = wire.files.filter { path in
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
    }

    /// Read one file's text (`session.file_read`) so users can tap lines to comment.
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
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map {
            String($0).replacingOccurrences(of: "\r", with: "")
        }
        return SessionFileContent(
            path: wire.path,
            size: wire.size,
            lines: lines,
            binary: false,
            truncated: wire.truncated ?? false
        )
    }

    /// Parse standard unified git diff output into per-file line arrays with line numbers.
    private static func parseUnifiedDiff(_ patch: String) -> [ParsedDiffFile] {
        var files: [ParsedDiffFile] = []
        var currentPath: String?
        var added = 0
        var removed = 0
        var lines: [ParsedDiffLine] = []
        var nextId = 0
        var oldLine = 0
        var newLine = 0
        var inHunk = false

        func flush() {
            guard let path = currentPath, !path.isEmpty else { return }
            files.append(ParsedDiffFile(path: path, added: added, removed: removed, lines: lines))
            currentPath = nil
            added = 0
            removed = 0
            lines = []
            inHunk = false
        }

        for raw in patch.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(raw)
            if line.hasPrefix("diff --git ") {
                flush()
                if let range = line.range(of: " b/") {
                    currentPath = String(line[range.upperBound...])
                }
            } else if line.hasPrefix("+++ b/") {
                currentPath = String(line.dropFirst(6))
            } else if line.hasPrefix("--- ") || line.hasPrefix("+++ ") || line.hasPrefix("index ") || line.hasPrefix("new file ") || line.hasPrefix("deleted file ") || line.hasPrefix("similarity ") || line.hasPrefix("rename ") {
                continue
            } else if line.hasPrefix("@@ ") {
                inHunk = true
                let (o, n) = parseHunkHeader(line)
                oldLine = o
                newLine = n
                lines.append(ParsedDiffLine(id: nextId, kind: .hunk, oldLine: nil, newLine: nil, text: line))
                nextId += 1
            } else if inHunk {
                if line.hasPrefix("+") {
                    added += 1
                    lines.append(ParsedDiffLine(id: nextId, kind: .added, oldLine: nil, newLine: newLine, text: String(line.dropFirst())))
                    newLine += 1
                    nextId += 1
                } else if line.hasPrefix("-") {
                    removed += 1
                    lines.append(ParsedDiffLine(id: nextId, kind: .removed, oldLine: oldLine, newLine: nil, text: String(line.dropFirst())))
                    oldLine += 1
                    nextId += 1
                } else if line.hasPrefix(" ") {
                    lines.append(ParsedDiffLine(id: nextId, kind: .context, oldLine: oldLine, newLine: newLine, text: String(line.dropFirst())))
                    oldLine += 1
                    newLine += 1
                    nextId += 1
                } else if line.hasPrefix("\\") {
                    continue
                }
            }
        }
        flush()
        return files
    }

    private static func parseHunkHeader(_ line: String) -> (Int, Int) {
        // Format: `@@ -oldStart[,oldCount] +newStart[,newCount] @@ ...`
        var oldStart = 1
        var newStart = 1
        for part in line.split(separator: " ") {
            if part.hasPrefix("-"), let n = Int(part.dropFirst().split(separator: ",").first ?? "") {
                oldStart = n
            } else if part.hasPrefix("+"), let n = Int(part.dropFirst().split(separator: ",").first ?? "") {
                newStart = n
            }
        }
        return (oldStart, newStart)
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
