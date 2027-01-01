import Foundation

/// The events of one session as this device has seen them, contiguous from
/// seq 1 to `lastSeq`. Events are deduplicated by `seq`; an event that
/// arrives ahead of a gap is held back until the gap is filled.
struct Transcript: Codable {
    var sessionId: String
    var events: [HostEvent] = []
    /// Highest seq such that every event 1...lastSeq is in `events`.
    var lastSeq: Int64 = 0
    /// Out-of-order events waiting for a gap to be filled. Not cached.
    var held: [Int64: HostEvent] = [:]

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case events
        case lastSeq = "last_seq"
    }

    init(sessionId: String) {
        self.sessionId = sessionId
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try c.decode(String.self, forKey: .sessionId)
        events = try c.decode([HostEvent].self, forKey: .events)
        lastSeq = try c.decode(Int64.self, forKey: .lastSeq)
        held = [:]
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(sessionId, forKey: .sessionId)
        try c.encode(events, forKey: .events)
        try c.encode(lastSeq, forKey: .lastSeq)
    }

    enum Ingest {
        case appended
        case duplicate
        /// Arrived ahead of a gap: re-subscribe from `lastSeq`.
        case gap
    }

    mutating func ingest(_ e: HostEvent) -> Ingest {
        if e.seq <= lastSeq || held[e.seq] != nil { return .duplicate }
        if e.seq != lastSeq + 1 {
            held[e.seq] = e
            return .gap
        }
        events.append(e)
        lastSeq = e.seq
        while let next = held.removeValue(forKey: lastSeq + 1) {
            events.append(next)
            lastSeq = next.seq
        }
        // Anything at or below lastSeq that is still held is a duplicate.
        held = held.filter { $0.key > lastSeq }
        return .appended
    }
}

// MARK: - Transcript rows

/// One row of the rendered transcript.
enum TranscriptRow: Identifiable {
    case prompt(seq: Int64, text: String, attachments: [AttachmentInfo], device: String?, ts: Int64)
    /// A message that was waiting for the agent and was not sent (the turn
    /// before it was stopped, or the session ended). `again`: sending it
    /// again is still on offer, until the conversation has moved on.
    case promptNotSent(seq: Int64, text: String, attachments: [AttachmentInfo], again: Bool)
    case agentMessage(seq: Int64, text: String)
    /// A file the agent sent: a recording, an image or any other file.
    case agentFile(seq: Int64, file: AgentFileInfo, ts: Int64)
    case thought(seq: Int64, text: String)
    case tool(ToolRow)
    /// A call that started a subagent, with the steps it took.
    case subagent(SubagentRun)
    case approvalRequested(seq: Int64, approval: PendingApprovalModel?, connector: String, tool: String)
    case approvalResolved(seq: Int64, decision: String, device: String, timedOut: Bool)
    case netDenied(seq: Int64, host: String, port: Int64?, reason: String)
    /// `signIn`: it failed for want of a login that can be signed in from the app.
    /// `count`: how many consecutive identical failure events collapsed into this row.
    case state(seq: Int64, state: String, reason: String?, fix: String?, signIn: Bool, count: Int = 1)
    /// `signIn`: it failed for want of a login that can be signed in from the app (protocol 25).
    case turnEnd(seq: Int64, stopReason: String, detail: String?, signIn: Bool)
    /// Boundary showing where a forked session branched from (protocol 28).
    case forkedFrom(seq: Int64, origin: SessionForkOrigin)
    /// A forkable point in the conversation (ACP `cursor_update`, protocol 28).
    case forkPoint(seq: Int64, cursorId: String, hasCheckpoint: Bool)
    /// The session went on with another agent here (`agent.changed`,
    /// protocol 35): `to` and `from` are the logins' names.
    case agentChanged(seq: Int64, to: String, from: String?)
    /// A resolved structured choice (`decision.requested` paired with `decision.resolved`).
    case decisionResolved(
        seq: Int64,
        title: String,
        labels: [String],
        answers: [ResolvedDecisionAnswer],
        note: String?,
        deferred: Bool,
        timedOut: Bool,
        withdrawn: Bool
    )

    var id: String {
        switch self {
        case let .prompt(seq, _, _, _, _): return "e\(seq)"
        case let .promptNotSent(seq, _, _, _): return "e\(seq)"
        case let .agentMessage(seq, _): return "e\(seq)"
        case let .agentFile(seq, _, _): return "e\(seq)"
        case let .thought(seq, _): return "e\(seq)"
        case let .tool(t): return "t\(t.callId)-\(t.seq)"
        case let .subagent(a): return "a\(a.callId)"
        case let .approvalRequested(seq, _, _, _): return "e\(seq)"
        case let .approvalResolved(seq, _, _, _): return "e\(seq)"
        case let .netDenied(seq, _, _, _): return "e\(seq)"
        case let .state(seq, _, _, _, _, _): return "e\(seq)"
        case let .turnEnd(seq, _, _, _): return "e\(seq)"
        case let .forkedFrom(seq, _): return "ff\(seq)"
        case let .forkPoint(_, cursorId, _): return "fp-\(cursorId)"
        case let .agentChanged(seq, _, _): return "e\(seq)"
        case let .decisionResolved(seq, _, _, _, _, _, _, _): return "e\(seq)"
        }
    }

    var eventSeq: Int64 {
        switch self {
        case let .prompt(seq, _, _, _, _): return seq
        case let .promptNotSent(seq, _, _, _): return seq
        case let .agentMessage(seq, _): return seq
        case let .agentFile(seq, _, _): return seq
        case let .thought(seq, _): return seq
        case let .tool(t): return t.seq
        case let .subagent(a): return a.seq
        case let .approvalRequested(seq, _, _, _): return seq
        case let .approvalResolved(seq, _, _, _): return seq
        case let .netDenied(seq, _, _, _): return seq
        case let .state(seq, _, _, _, _, _): return seq
        case let .turnEnd(seq, _, _, _): return seq
        case let .forkedFrom(seq, _): return seq
        case let .forkPoint(seq, _, _): return seq
        case let .agentChanged(seq, _, _): return seq
        case let .decisionResolved(seq, _, _, _, _, _, _, _): return seq
        }
    }
}

/// One answered sub-question recorded on a `decision.resolved` transcript row.
struct ResolvedDecisionAnswer: Hashable {
    var prompt: String
    var labels: [String]
    var other: String?
}

/// A tool call and (once known) its result.
struct ToolRow {
    var seq: Int64
    var callId: String
    var name: String
    var source: String
    var connectorName: String?
    var arguments: JSONValue
    /// `nil` while running; otherwise `completed`, `failed` or `denied`.
    var status: String?
    var output: String?
    var truncated: Bool
    var sandboxDenied: Bool
    var exitCode: Int64?
    /// It ran without asking because of the session's approval mode
    /// (`ran_without_asking` on its result, protocol 22).
    var ranWithoutAsking: Bool = false
}

/// A subagent: the `Agent`/`Task` call that started it, what it did (its
/// own tool calls and messages, which stay out of the main transcript) and,
/// once its call has a result, its report.
struct SubagentRun {
    enum Step {
        case tool(ToolRow)
        case message(seq: Int64, text: String)
    }

    var seq: Int64
    var callId: String
    var description: String
    var agentType: String
    var prompt: String
    var background: Bool
    var startedAt: Int64
    var endedAt: Int64?
    /// `nil` while running; otherwise `completed`, `failed` or `denied`.
    var status: String?
    var report: String?
    var steps: [Step] = []

    var isRunning: Bool { status == nil }
    var failed: Bool { status != nil && status != "completed" }
    var title: String { description.isEmpty ? "Subagent" : description }
    var toolSteps: [ToolRow] { steps.compactMap { if case let .tool(t) = $0 { return t }; return nil } }
    var stepCount: Int { toolSteps.count }
    var latestTool: ToolRow? { toolSteps.last }

    /// "Explore agent".
    var agentLabel: String { agentType.isEmpty ? "Agent" : "\(agentType) agent" }

    /// Milliseconds it ran (so far, given `now`).
    func elapsed(now: Int64) -> Int64 { max(0, (endedAt ?? now) - startedAt) }

    /// Is this `tool.call` payload one that starts a subagent?
    static func starts(_ p: JSONValue) -> Bool {
        if case .object = p["subagent"] { return true }
        let tool = p["tool_name"].string ?? ""
        return tool == "Agent" || tool == "Task"
    }
}

/// "38s", "1m 12s", "1h 4m".
func formatDuration(ms: Int64) -> String {
    let s = ms / 1000
    if s < 60 { return "\(s)s" }
    if s < 3600 { return "\(s / 60)m \(s % 60)s" }
    return "\(s / 3600)h \((s % 3600) / 60)m"
}

/// A video's length as a clock: "0:42", "12:05", "1:02:09".
func formatClock(ms: Int64) -> String {
    let s = max(0, Int((Double(ms) / 1000).rounded()))
    if s >= 3600 { return String(format: "%d:%02d:%02d", s / 3600, (s % 3600) / 60, s % 60) }
    return String(format: "%d:%02d", s / 60, s % 60)
}

/// The first few lines of Markdown as plain text, for a preview.
func markdownPreview(_ text: String, lines: Int = 3) -> String {
    var out: [String] = []
    var inFence = false
    for raw in text.split(separator: "\n", omittingEmptySubsequences: true) {
        var line = raw.trimmingCharacters(in: .whitespaces)
        if line.hasPrefix("```") || line.hasPrefix("~~~") { inFence.toggle(); continue }
        if inFence || line.isEmpty || line.allSatisfy({ "-*_=|: ".contains($0) }) { continue }
        while let f = line.first, "#>".contains(f) { line = String(line.dropFirst()).trimmingCharacters(in: .whitespaces) }
        for m in ["- ", "* ", "+ "] where line.hasPrefix(m) { line = "• " + line.dropFirst(2) }
        for token in ["**", "__", "`"] { line = line.replacingOccurrences(of: token, with: "") }
        // [text](url) → text
        while let open = line.range(of: "]("), let lb = line[..<open.lowerBound].lastIndex(of: "["),
              let close = line[open.upperBound...].firstIndex(of: ")") {
            let label = line[line.index(after: lb)..<open.lowerBound]
            line.replaceSubrange(lb...close, with: label)
        }
        out.append(line)
        if out.count == lines { break }
    }
    return out.joined(separator: "\n")
}

/// A message still waiting for the agent: queued behind a turn, or held back.
struct QueuedPrompt: Identifiable {
    /// Its `prompt` event's seq (what `session.prompt_remove` takes).
    var seq: Int64
    var text: String
    var attachments: [AttachmentInfo]
    var id: Int64 { seq }
}

/// Returns a mask aligned with `events` where `true` marks events hidden by a
/// `session.rewound` event (including the `session.rewound` markers themselves).
func rewoundMask(_ events: [HostEvent]) -> [Bool] {
    var hidden = Array(repeating: false, count: events.count)
    var minCutoff = Int64.max
    var replacedPrompts: Set<Int64> = []
    for idx in stride(from: events.count - 1, through: 0, by: -1) {
        let e = events[idx]
        if e.type == EventKind.sessionRewound {
            hidden[idx] = true
            if e.seq <= minCutoff {
                if let cutoff = e.payload["cutoff_seq"].int {
                    minCutoff = min(minCutoff, cutoff)
                }
                if let pseq = e.payload["replaced_prompt_seq"].int {
                    replacedPrompts.insert(pseq)
                }
            }
        } else if e.type == EventKind.sessionCursor {
            let cutoff = e.payload["cutoff_seq"].int ?? e.seq
            if cutoff > minCutoff {
                hidden[idx] = true
            }
        } else if e.seq > minCutoff || (e.type == EventKind.prompt && replacedPrompts.contains(e.seq)) {
            hidden[idx] = true
        }
    }
    return hidden
}

/// Active events remaining after applying any `session.rewound` events.
func activeEvents(_ events: [HostEvent]) -> [HostEvent] {
    let mask = rewoundMask(events)
    return zip(events, mask).compactMap { e, h in h ? nil : e }
}

/// Prompt seqs that have already been sent to the agent and can be rewound
/// and edited in-place for `session`.
func editablePromptSeqs(session: SessionInfo, events: [HostEvent]) -> Set<Int64> {
    guard !session.isArchived,
          session.state == SessionStateName.idle
            || session.state == SessionStateName.running
            || session.state == SessionStateName.waitingApproval
    else { return [] }
    let active = activeEvents(events)
    var dropped: Set<Int64> = []
    var startedAt: [Int64: Int64] = [:]
    var cursors: [Int64] = []
    // The newest handoff to another agent: what is older was said to an
    // agent whose conversation this one cannot rewind. Its cursors don't
    // count, and a message from before it (or the first after it) is
    // answered afresh, with the host's brief of what came before. As the
    // host decides.
    let seam = active.last(where: { $0.type == EventKind.agentChanged })?.seq ?? 0
    for e in active {
        let p = e.payload
        switch e.type {
        case EventKind.promptDropped:
            if let seq = p["prompt_seq"].int { dropped.insert(seq) }
        case EventKind.sessionState:
            if p["state"].string == SessionStateName.running, let seq = p["prompt_seq"].int {
                startedAt[seq] = e.seq
            }
        case EventKind.sessionCursor:
            if p["can_fork"].bool == true, e.seq >= seam,
               let cid = p["cursor_id"].string, !cid.isEmpty {
                cursors.append(p["cutoff_seq"].int ?? e.seq)
            }
        default:
            break
        }
    }
    var startedPrompts: [(seq: Int64, start: Int64)] = []
    for e in active where e.type == EventKind.prompt && !dropped.contains(e.seq) {
        if e.payload["tracked"].bool == true {
            if let runSeq = startedAt[e.seq] {
                startedPrompts.append((e.seq, runSeq))
            }
        } else {
            startedPrompts.append((e.seq, e.seq))
        }
    }
    var editable: Set<Int64> = []
    for item in startedPrompts {
        let hasEarlier = startedPrompts.contains { $0.seq != item.seq && $0.start < item.start }
        if !hasEarlier && session.forkedFrom == nil {
            editable.insert(item.seq)
            continue
        }
        if seam > 0, !startedPrompts.contains(where: { $0.seq != item.seq && $0.start > seam && $0.start < item.start }) {
            editable.insert(item.seq)
            continue
        }
        if session.canAskSideQuestions {
            let hasCursor = cursors.contains { cutoff in
                cutoff < item.start
                    && !startedPrompts.contains { $0.seq != item.seq && $0.start > cutoff && $0.start < item.start }
            }
            if hasCursor { editable.insert(item.seq) }
        }
    }
    return editable
}

/// What the log says became of a session's messages. A host from protocol 15
/// marks each `prompt` event `tracked`: such a message waits for the agent
/// until its turn begins (the `running` state event that names it in
/// `prompt_seq`) or it is dropped (`prompt.dropped`). Messages from older
/// hosts aren't tracked and show where they were recorded.
struct PromptFates {
    /// Tracked `prompt` events by seq.
    private(set) var tracked: [Int64: HostEvent] = [:]
    private var started: Set<Int64> = []
    private var dropped: Set<Int64> = []
    /// The seq of the last event that began a turn.
    private(set) var lastStart: Int64 = 0

    init(_ events: [HostEvent]) {
        for e in activeEvents(events) {
            let p = e.payload
            switch e.type {
            case EventKind.prompt:
                if p["tracked"].bool == true { tracked[e.seq] = e }
            case EventKind.sessionState:
                if p["state"].string == SessionStateName.running, let seq = p["prompt_seq"].int {
                    started.insert(seq)
                    lastStart = e.seq
                }
            case EventKind.promptDropped:
                if let seq = p["prompt_seq"].int { dropped.insert(seq) }
            default:
                break
            }
        }
    }

    /// The messages still waiting, oldest first.
    var waiting: [QueuedPrompt] {
        tracked.values
            .filter { !started.contains($0.seq) && !dropped.contains($0.seq) }
            .sorted { $0.seq < $1.seq }
            .map { QueuedPrompt(seq: $0.seq, text: $0.payload["text"].string ?? "", attachments: AttachmentInfo.list(from: $0.payload["attachments"])) }
    }
}

/// The messages of a session still waiting for the agent, oldest first.
func queuedPrompts(_ events: [HostEvent]) -> [QueuedPrompt] {
    PromptFates(events).waiting
}

/// Turn raw events into rows, laid out like the desktop transcript:
/// tool results are merged into their tool-call rows. A subagent is one
/// row; its own tool calls and messages go into that row, not the main
/// flow.
func buildRows(_ events: [HostEvent]) -> [TranscriptRow] {
    let active = activeEvents(events)
    var rows: [TranscriptRow] = []
    // A tracked message shows where its turn began or where it was dropped,
    // not where it was recorded; while it waits it is not a row at all (see
    // `queuedPrompts`).
    let fates = PromptFates(active)
    func promptRow(_ e: HostEvent) -> TranscriptRow {
        .prompt(
            seq: e.seq,
            text: e.payload["text"].string ?? "",
            attachments: AttachmentInfo.list(from: e.payload["attachments"]),
            device: e.payload["device"].string.map(deviceDisplayName),
            ts: e.ts
        )
    }
    var toolIndex: [String: Int] = [:]
    /// A subagent's call id → its row.
    var agentIndex: [String: Int] = [:]
    /// A child tool call's id → (its subagent's row, its step).
    var childIndex: [String: (Int, Int)] = [:]
    /// Pending `decision.requested` metadata keyed by `decision_id`.
    var decisionRequested: [String: (seq: Int64, title: String)] = [:]
    func withAgent(_ id: String, _ f: (inout SubagentRun) -> Void) -> Bool {
        guard let i = agentIndex[id], case var .subagent(a) = rows[i] else { return false }
        f(&a)
        rows[i] = .subagent(a)
        return true
    }
    func toolRow(_ e: HostEvent) -> ToolRow {
        let p = e.payload
        return ToolRow(
            seq: e.seq,
            callId: p["tool_call_id"].string ?? "seq\(e.seq)",
            name: p["name"].string ?? "tool",
            source: p["source"].string ?? "sandbox",
            connectorName: p["connector_name"].string,
            arguments: p["arguments"],
            status: nil,
            output: nil,
            truncated: false,
            sandboxDenied: false,
            exitCode: nil
        )
    }
    func applyResult(_ p: JSONValue, to row: inout ToolRow) {
        row.status = p["status"].string
        row.output = p["output"].string
        row.truncated = p["truncated"].bool ?? false
        row.sandboxDenied = p["sandbox_denied"].bool ?? false
        row.exitCode = p["exit_code"].int
        row.ranWithoutAsking = p["ran_without_asking"].bool ?? false
    }
    for e in active {
        let p = e.payload
        // A subagent's own steps: into its row, never the main flow.
        let parent = p["parent_tool_call_id"].string ?? ""
        let isChildResult = e.type == EventKind.toolResult && childIndex[p["tool_call_id"].string ?? ""] != nil
        if isChildResult || (!parent.isEmpty &&
            [EventKind.toolCall, EventKind.toolResult, EventKind.subagentMessage].contains(e.type)) {
            switch e.type {
            case EventKind.toolCall:
                // (A subagent inside a subagent is one more step of the outer one.)
                let row = toolRow(e)
                _ = withAgent(parent) { a in
                    childIndex[row.callId] = (agentIndex[parent]!, a.steps.count)
                    a.steps.append(.tool(row))
                }
            case EventKind.toolResult:
                let id = p["tool_call_id"].string ?? ""
                if let (i, step) = childIndex[id], case var .subagent(a) = rows[i],
                   step < a.steps.count, case var .tool(t) = a.steps[step] {
                    applyResult(p, to: &t)
                    a.steps[step] = .tool(t)
                    rows[i] = .subagent(a)
                }
            default:
                let text = p["text"].string ?? ""
                if !text.isEmpty {
                    _ = withAgent(parent) { $0.steps.append(.message(seq: e.seq, text: text)) }
                }
            }
            continue
        }
        switch e.type {
        case EventKind.prompt:
            if fates.tracked[e.seq] == nil { rows.append(promptRow(e)) }
        case EventKind.promptDropped:
            // Taken back by its sender: nothing to show.
            if p["reason"].string != "removed", let seq = p["prompt_seq"].int, let said = fates.tracked[seq] {
                rows.append(.promptNotSent(
                    seq: said.seq,
                    text: said.payload["text"].string ?? "",
                    attachments: AttachmentInfo.list(from: said.payload["attachments"]),
                    again: fates.lastStart < e.seq
                ))
            }
        case EventKind.agentMessage:
            rows.append(.agentMessage(seq: e.seq, text: p["text"].string ?? ""))
        case EventKind.agentThought:
            rows.append(.thought(seq: e.seq, text: p["text"].string ?? ""))
        case EventKind.agentFile:
            if let file = AgentFileInfo(payload: p) {
                rows.append(.agentFile(seq: e.seq, file: file, ts: e.ts))
            }
        case EventKind.toolCall:
            let row = toolRow(e)
            if SubagentRun.starts(p) {
                let sub = p["subagent"]
                let args = p["arguments"]
                agentIndex[row.callId] = rows.count
                rows.append(.subagent(SubagentRun(
                    seq: e.seq,
                    callId: row.callId,
                    description: sub["description"].string ?? args["description"].string ?? "",
                    agentType: sub["agent_type"].string ?? args["subagent_type"].string ?? "",
                    prompt: sub["prompt"].string ?? args["prompt"].string ?? "",
                    background: p["background"].bool ?? args["run_in_background"].bool ?? false,
                    startedAt: e.ts
                )))
            } else {
                toolIndex[row.callId] = rows.count
                rows.append(.tool(row))
            }
        case EventKind.toolResult:
            let id = p["tool_call_id"].string ?? ""
            if withAgent(id, { a in
                a.status = p["status"].string ?? "completed"
                a.report = p["output"].string
                a.endedAt = e.ts
            }) {
                break
            }
            if let i = toolIndex[id], case var .tool(row) = rows[i] {
                applyResult(p, to: &row)
                rows[i] = .tool(row)
            } else {
                // A result whose call we never saw: show it on its own.
                rows.append(.tool(ToolRow(
                    seq: e.seq,
                    callId: id.isEmpty ? "seq\(e.seq)" : id,
                    name: p["name"].string ?? "tool",
                    source: p["source"].string ?? "sandbox",
                    connectorName: nil,
                    arguments: .null,
                    status: p["status"].string,
                    output: p["output"].string,
                    truncated: p["truncated"].bool ?? false,
                    sandboxDenied: p["sandbox_denied"].bool ?? false,
                    exitCode: p["exit_code"].int,
                    ranWithoutAsking: p["ran_without_asking"].bool ?? false
                )))
            }
        case EventKind.approvalRequested:
            rows.append(.approvalRequested(
                seq: e.seq,
                approval: p.decode(PendingApprovalModel.self),
                connector: p["connector_name"].string ?? "connector",
                tool: p["tool"].string ?? "tool"
            ))
        case EventKind.approvalResolved:
            rows.append(.approvalResolved(
                seq: e.seq,
                // Withdrawn: the agent stopped waiting before anyone answered.
                decision: p["withdrawn"].bool == true ? "withdrawn" : (p["decision"].string ?? ""),
                device: deviceDisplayName(p["device"].string ?? ""),
                timedOut: p["timed_out"].bool ?? false
            ))
        case EventKind.netDenied:
            rows.append(.netDenied(
                seq: e.seq,
                host: p["host"].string ?? "?",
                port: p["port"].int,
                reason: p["reason"].string ?? ""
            ))
        case EventKind.decisionRequested:
            if let did = p["decision_id"].string {
                decisionRequested[did] = (seq: e.seq, title: p["title"].string ?? "Agent choice")
            }
        case EventKind.decisionResolved:
            let did = p["decision_id"].string ?? ""
            let req = decisionRequested[did]
            let title = req?.title ?? p["title"].string ?? "Agent choice"
            let deferred = p["deferred"].bool ?? false
            let timedOut = p["timed_out"].bool ?? false
            let withdrawn = p["withdrawn"].bool ?? false
            var answers: [ResolvedDecisionAnswer] = []
            if case let .array(arr) = p["answers"] {
                for item in arr {
                    let prompt = item["prompt"].string ?? ""
                    var lbls: [String] = []
                    if case let .array(la) = item["option_labels"] {
                        lbls = la.compactMap(\.string)
                    }
                    let other = item["other"].string.flatMap { $0.isEmpty ? nil : $0 }
                    answers.append(ResolvedDecisionAnswer(prompt: prompt, labels: lbls, other: other))
                }
            }
            var labels: [String] = []
            if case let .array(la) = p["option_labels"] {
                labels = la.compactMap(\.string)
            }
            if labels.isEmpty, let one = p["option_label"].string ?? p["option_id"].string, !one.isEmpty {
                labels = [one]
            }
            let note = p["note"].string?.trimmingCharacters(in: .whitespacesAndNewlines)
            rows.append(.decisionResolved(
                seq: req?.seq ?? e.seq,
                title: title,
                labels: labels,
                answers: answers,
                note: (note?.isEmpty == false) ? note : nil,
                deferred: deferred,
                timedOut: timedOut,
                withdrawn: withdrawn
            ))
        case EventKind.agentChanged:
            rows.append(.agentChanged(
                seq: e.seq,
                to: p["to"]["name"].string ?? "another agent",
                from: p["from"]["name"].string
            ))
        case EventKind.sessionState:
            if let origin = p["forked_from"].decode(SessionForkOrigin.self) {
                rows.append(.forkedFrom(seq: e.seq, origin: origin))
                break
            }
            // The turn of a message that waited begins here.
            if p["state"].string == SessionStateName.running, let seq = p["prompt_seq"].int, let said = fates.tracked[seq] {
                rows.append(promptRow(said))
            }
            let state = p["state"].string ?? ""
            let reason = p["reason"].string
            let fix = p["fix"].string
            let signIn = p["sign_in"].bool ?? false
            // Collapse consecutive identical failure events (ignoring hidden
            // intermediate states like `starting` / `resuming` between retries).
            if state == SessionStateName.failed,
               let prevIdx = rows.lastIndex(where: { row in
                   if case let .state(_, s, _, _, _, _) = row {
                       return s == SessionStateName.failed || s == SessionStateName.ended || s == SessionStateName.created
                   }
                   return true
               }),
               case let .state(_, prevState, prevReason, prevFix, prevSignIn, prevCount) = rows[prevIdx],
               prevState == SessionStateName.failed,
               prevReason == reason, prevFix == fix, prevSignIn == signIn
            {
                rows[prevIdx] = .state(
                    seq: e.seq,
                    state: state,
                    reason: reason,
                    fix: fix,
                    signIn: signIn,
                    count: prevCount + 1
                )
            } else {
                rows.append(.state(
                    seq: e.seq,
                    state: state,
                    reason: reason,
                    fix: fix,
                    signIn: signIn,
                    count: 1
                ))
            }
        case EventKind.turnEnd:
            // A subagent the turn waited on can't outlive it (one in the
            // background can): if it never reported, it was stopped.
            for i in agentIndex.values {
                if case var .subagent(a) = rows[i], a.isRunning, !a.background {
                    a.status = "interrupted"
                    a.endedAt = e.ts
                    rows[i] = .subagent(a)
                }
            }
            let stop = p["stop_reason"].string ?? "end_turn"
            let detail = p["host_reason"].string ?? p["error"].string
            rows.append(.turnEnd(seq: e.seq, stopReason: stop, detail: detail, signIn: p["sign_in"].bool ?? false))
        default:
            break
        }
    }
    // Insert forkable cursor dividers right after the last row at or before each cutoff seq.
    var cursors: [(cutoff: Int64, seq: Int64, id: String, hasCheckpoint: Bool)] = []
    var seenCutoffs: Set<Int64> = []
    for e in active where e.type == EventKind.sessionCursor {
        let p = e.payload
        guard p["can_fork"].bool == true, let cid = p["cursor_id"].string, !cid.isEmpty else { continue }
        let cutoff = p["cutoff_seq"].int ?? e.seq
        guard seenCutoffs.insert(cutoff).inserted else { continue }
        cursors.append((cutoff: cutoff, seq: e.seq, id: cid, hasCheckpoint: p["has_checkpoint"].bool ?? false))
    }
    cursors.sort { $0.cutoff < $1.cutoff }
    for c in cursors.reversed() {
        if let idx = rows.lastIndex(where: { $0.eventSeq <= c.cutoff }) {
            rows.insert(.forkPoint(seq: c.seq, cursorId: c.id, hasCheckpoint: c.hasCheckpoint), at: idx + 1)
        }
    }
    return rows
}

/// What to say at the end of the transcript while the agent is quiet: from
/// Send until its first word or tool call, and between steps of a turn.
/// `nil` while something else shows the work (a running tool, a subagent,
/// an approval) or there is no work. `pending`: a prompt from this device
/// is on its way to the host.
func quietWork(state: String, rows: [TranscriptRow], pending: Bool) -> String? {
    let starting = state == SessionStateName.created || state == SessionStateName.starting
    let label = starting ? "Starting…" : "Working…"
    let last = rows.last
    // Sent between turns: the host starts one as soon as it has the prompt
    // (recorded just before the session says it's running).
    if state == SessionStateName.idle {
        if pending { return label }
        if case .prompt? = last { return label }
        return nil
    }
    guard starting || state == SessionStateName.running else { return nil }
    switch last {
    case let .tool(t)? where t.status == nil: return nil
    case let .subagent(a)? where a.isRunning: return nil
    case .approvalRequested?: return nil
    default: return label
    }
}

/// The subagents still running in these events.
func runningSubagents(_ events: [HostEvent]) -> [SubagentRun] {
    buildRows(events).compactMap { if case let .subagent(a) = $0, a.isRunning { return a }; return nil }
}

/// How many subagents are still running, without building the rows (for
/// the sessions list).
func runningSubagentCount(_ events: [HostEvent]) -> Int {
    var running: [String: Bool] = [:]  // call id → background
    for e in events {
        let p = e.payload
        switch e.type {
        case EventKind.toolCall:
            if (p["parent_tool_call_id"].string ?? "").isEmpty, SubagentRun.starts(p),
               let id = p["tool_call_id"].string {
                running[id] = p["background"].bool ?? p["arguments"]["run_in_background"].bool ?? false
            }
        case EventKind.toolResult:
            if let id = p["tool_call_id"].string { running[id] = nil }
        case EventKind.turnEnd:
            running = running.filter { $0.value }
        default:
            break
        }
    }
    return running.count
}

/// A device as people read it: its name. Older events say "iPhone (dev_…)";
/// the id in brackets is left out.
func deviceDisplayName(_ label: String) -> String {
    guard label.hasSuffix(")"), let r = label.range(of: " (dev_", options: .backwards) else { return label }
    return String(label[..<r.lowerBound])
}
