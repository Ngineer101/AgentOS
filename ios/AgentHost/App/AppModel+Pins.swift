import Foundation

/// Host-synced session message and section pins (`message_pin.*`, protocol 39).
extension AppModel {
    var hostSupportsMessagePins: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.messagePinProtocolVersion
    }

    func messagePins(for sessionId: String) -> [MessagePinModel] {
        messagePins[sessionId] ?? []
    }

    /// Pins for `sessionId` whose target event has not been hidden by an in-place rewind.
    func activeMessagePins(for sessionId: String) -> [MessagePinModel] {
        let all = messagePins(for: sessionId)
        guard let events = transcripts[sessionId]?.events, !events.isEmpty else { return all }
        let activeSeqs = Set(activeEvents(events).map(\.seq))
        return all.filter { activeSeqs.contains($0.eventSeq) }
    }

    func findMessagePin(sessionId: String, eventSeq: Int64, blockAnchor: String? = nil) -> MessagePinModel? {
        messagePins(for: sessionId).first {
            $0.eventSeq == eventSeq && $0.blockAnchor == blockAnchor
        }
    }

    func loadMessagePins(sessionId: String) async {
        guard hostSupportsMessagePins else { return }
        #if DEBUG
        if isDemo { return }
        #endif
        if let list: [MessagePinModel] = try? await call(RPC.messagePinList, ["session_id": sessionId]) {
            messagePins[sessionId] = list.sorted { $0.createdAt > $1.createdAt }
        }
    }

    /// Toggle pinning on a message or a specific Markdown section/block.
    func toggleMessagePin(
        sessionId: String,
        eventSeq: Int64,
        blockAnchor: String? = nil,
        kind: MessagePinKind,
        title: String? = nil,
        excerpt: String? = nil
    ) async {
        if let existing = findMessagePin(sessionId: sessionId, eventSeq: eventSeq, blockAnchor: blockAnchor) {
            await removeMessagePin(sessionId: sessionId, pinId: existing.pinId)
            return
        }
        #if DEBUG
        if isDemo || !hostSupportsMessagePins {
            let now = Int64(Date().timeIntervalSince1970 * 1000)
            let rawExcerpt = (excerpt?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? ""
            let rawTitle = (title?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
                ?? Self.derivePinTitle(from: rawExcerpt, kind: kind)
            let pin = MessagePinModel(
                pinId: "mpin-\(UUID().uuidString.prefix(8).lowercased())",
                sessionId: sessionId,
                eventSeq: eventSeq,
                blockAnchor: blockAnchor,
                kind: blockAnchor != nil ? .section : kind,
                title: rawTitle,
                excerpt: rawExcerpt,
                createdAt: now,
                updatedAt: now
            )
            upsertMessagePin(pin)
            return
        }
        #endif
        guard hostSupportsMessagePins else { return }
        var args: [String: Any] = [
            "session_id": sessionId,
            "event_seq": Int(eventSeq),
            "kind": kind.rawValue,
        ]
        if let blockAnchor, !blockAnchor.isEmpty { args["block_anchor"] = blockAnchor }
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
            args["title"] = title
        }
        if let excerpt = excerpt?.trimmingCharacters(in: .whitespacesAndNewlines), !excerpt.isEmpty {
            args["excerpt"] = excerpt
        }
        if let saved: MessagePinModel = try? await call(RPC.messagePinAdd, args) {
            upsertMessagePin(saved)
        }
    }

    func renameMessagePin(sessionId: String, pinId: String, title: String) async {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let clipped = String(trimmed.prefix(RPC.maxMessagePinTitle))
        if var list = messagePins[sessionId], let i = list.firstIndex(where: { $0.pinId == pinId }) {
            list[i].title = clipped
            messagePins[sessionId] = list
        }
        #if DEBUG
        if isDemo { return }
        #endif
        guard hostSupportsMessagePins else { return }
        if let updated: MessagePinModel = try? await call(RPC.messagePinUpdate, [
            "pin_id": pinId,
            "title": clipped,
        ]) {
            upsertMessagePin(updated)
        }
    }

    func removeMessagePin(sessionId: String, pinId: String) async {
        messagePins[sessionId]?.removeAll { $0.pinId == pinId }
        #if DEBUG
        if isDemo { return }
        #endif
        guard hostSupportsMessagePins else { return }
        let _: JSONValue? = try? await call(RPC.messagePinRemove, ["pin_id": pinId])
    }

    func applyMessagePinChanged(_ data: Data) {
        guard let ch = try? JSONDecoder().decode(MessagePinChangedModel.self, from: data) else { return }
        if ch.removed == true {
            messagePins[ch.sessionId]?.removeAll { $0.pinId == ch.pinId }
        } else if let pin = ch.pin {
            upsertMessagePin(pin)
        }
    }

    private func upsertMessagePin(_ pin: MessagePinModel) {
        var list = messagePins[pin.sessionId] ?? []
        if let i = list.firstIndex(where: { $0.pinId == pin.pinId }) {
            list[i] = pin
        } else {
            list.insert(pin, at: 0)
        }
        list.sort { $0.createdAt > $1.createdAt }
        messagePins[pin.sessionId] = list
    }

    static func derivePinTitle(from excerpt: String, kind: MessagePinKind) -> String {
        for raw in excerpt.split(separator: "\n", omittingEmptySubsequences: true) {
            var line = raw.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("```") || line.hasPrefix("~~~") { continue }
            while let f = line.first, "#>*- ".contains(f) {
                line = String(line.dropFirst()).trimmingCharacters(in: .whitespaces)
            }
            if line.hasPrefix("[ ] ") || line.hasPrefix("[x] ") || line.hasPrefix("[X] ") {
                line = String(line.dropFirst(4)).trimmingCharacters(in: .whitespaces)
            }
            line = line.replacingOccurrences(of: "**", with: "")
                .replacingOccurrences(of: "__", with: "")
                .replacingOccurrences(of: "`", with: "")
                .trimmingCharacters(in: .whitespaces)
            if !line.isEmpty {
                return line.count > 72 ? String(line.prefix(71)) + "…" : line
            }
        }
        switch kind {
        case .prompt: return "Pinned prompt"
        case .reply: return "Pinned reply"
        case .section: return "Pinned section"
        case .decision: return "Pinned choice"
        }
    }
}
