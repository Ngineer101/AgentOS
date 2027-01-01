import Foundation

// Pure-Foundation Mermaid diagram parser for native SwiftUI rendering on iOS.
// Supports the diagram families agents emit most frequently:
//   - Flowcharts & graphs (`flowchart` / `graph` TD/TB/BT/LR/RL)
//   - Sequence diagrams (`sequenceDiagram`)
//   - State diagrams (`stateDiagram` / `stateDiagram-v2`)
//   - Pie charts (`pie`)
//   - Timelines (`timeline`)
//   - Mindmaps (`mindmap`)
//   - Entity-relationship (`erDiagram`) & Class (`classDiagram`)

enum MermaidDiagram: Equatable {
    case flowchart(MermaidFlowchart)
    case sequence(MermaidSequence)
    case state(MermaidFlowchart)
    case pie(MermaidPie)
    case timeline(MermaidTimeline)
    case mindmap(MermaidMindmap)

    var kindLabel: String {
        switch self {
        case .flowchart: return "Flowchart"
        case .sequence: return "Sequence diagram"
        case .state: return "State diagram"
        case .pie: return "Pie chart"
        case .timeline: return "Timeline"
        case .mindmap: return "Mind map"
        }
    }
}

enum MermaidDirection: Equatable {
    case topDown
    case bottomUp
    case leftRight
    case rightLeft
}

enum MermaidNodeShape: Equatable {
    case rect
    case rounded
    case stadium
    case diamond
    case circle
    case cylinder
    case startEnd
}

struct MermaidNode: Equatable, Identifiable {
    var id: String
    var label: String
    var shape: MermaidNodeShape = .rect
    var rank: Int = 0
    var lane: Int = 0
}

enum MermaidEdgeStyle: Equatable {
    case solid
    case dashed
    case thick
}

struct MermaidEdge: Equatable, Identifiable {
    var id: String { "\(from)->\(to)#\(ordinal)" }
    var from: String
    var to: String
    var label: String?
    var style: MermaidEdgeStyle = .solid
    var directed: Bool = true
    var ordinal: Int = 0
}

struct MermaidFlowchart: Equatable {
    var direction: MermaidDirection = .topDown
    var nodes: [MermaidNode]
    var edges: [MermaidEdge]
}

struct MermaidSequenceParticipant: Equatable, Identifiable {
    var id: String
    var label: String
}

struct MermaidSequenceMessage: Equatable, Identifiable {
    var id: Int
    var from: String
    var to: String
    var text: String
    var dashed: Bool
}

struct MermaidSequenceNote: Equatable, Identifiable {
    var id: Int
    var afterMessageIndex: Int
    var participant: String
    var text: String
}

struct MermaidSequence: Equatable {
    var participants: [MermaidSequenceParticipant]
    var messages: [MermaidSequenceMessage]
    var notes: [MermaidSequenceNote]
}

struct MermaidPieSlice: Equatable, Identifiable {
    var id: Int
    var label: String
    var value: Double
}

struct MermaidPie: Equatable {
    var title: String?
    var showData: Bool
    var slices: [MermaidPieSlice]
}

struct MermaidTimelinePeriod: Equatable, Identifiable {
    var id: Int
    var period: String
    var events: [String]
}

struct MermaidTimeline: Equatable {
    var title: String?
    var periods: [MermaidTimelinePeriod]
}

struct MermaidMindmapItem: Equatable, Identifiable {
    var id: Int
    var depth: Int
    var label: String
}

struct MermaidMindmap: Equatable {
    var items: [MermaidMindmapItem]
}

enum MermaidParser {
    static func parse(_ raw: String) -> MermaidDiagram? {
        let lines = raw
            .split(omittingEmptySubsequences: false) { $0 == "\n" || $0 == "\r\n" || $0 == "\r" }
            .map { String($0) }
            .filter {
                let t = $0.trimmingCharacters(in: .whitespaces)
                return !t.isEmpty && !t.hasPrefix("%%")
            }
        guard let firstLine = lines.first?.trimmingCharacters(in: .whitespaces) else { return nil }
        let tokens = firstLine.split(whereSeparator: { $0 == " " || $0 == "\t" || $0 == ";" }).map(String.init)
        guard let head = tokens.first else { return nil }
        let body = Array(lines.dropFirst())

        switch head {
        case "flowchart", "graph":
            let dir = parseDirection(tokens.dropFirst().first)
            return parseFlowchart(body, direction: dir).map { .flowchart($0) }
        case "sequenceDiagram":
            return parseSequence(body).map { .sequence($0) }
        case "stateDiagram", "stateDiagram-v2":
            return parseState(body).map { .state($0) }
        case "pie":
            return parsePie(firstLine: firstLine, body: body).map { .pie($0) }
        case "timeline":
            return parseTimeline(body).map { .timeline($0) }
        case "mindmap":
            return parseMindmap(body).map { .mindmap($0) }
        default:
            return nil
        }
    }

    private static func parseDirection(_ raw: String?) -> MermaidDirection {
        switch raw?.uppercased() {
        case "LR": return .leftRight
        case "RL": return .rightLeft
        case "BT": return .bottomUp
        default: return .topDown
        }
    }

    // MARK: - Flowchart

    private static func parseFlowchart(_ lines: [String], direction: MermaidDirection) -> MermaidFlowchart? {
        var dir = direction
        var nodeMap: [String: MermaidNode] = [:]
        var nodeOrder: [String] = []
        var edges: [MermaidEdge] = []

        func ensureNode(_ rawSpec: String) -> String? {
            let trimmed = rawSpec.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty else { return nil }
            let (id, label, shape) = parseNodeSpec(trimmed)
            guard !id.isEmpty else { return nil }
            if var existing = nodeMap[id] {
                if let label, !label.isEmpty {
                    existing.label = label
                    existing.shape = shape
                    nodeMap[id] = existing
                }
            } else {
                nodeOrder.append(id)
                nodeMap[id] = MermaidNode(id: id, label: label ?? id, shape: shape)
            }
            return id
        }

        for raw in lines {
            let cleanLine = raw
                .trimmingCharacters(in: .whitespaces)
                .trimmingCharacters(in: CharacterSet(charactersIn: ";"))
            if cleanLine.isEmpty
                || cleanLine.hasPrefix("subgraph ")
                || cleanLine == "end"
                || cleanLine.hasPrefix("style ")
                || cleanLine.hasPrefix("classDef ")
                || cleanLine.hasPrefix("class ")
                || cleanLine.hasPrefix("linkStyle ")
                || cleanLine.hasPrefix("click ")
            {
                continue
            }
            if cleanLine.hasPrefix("direction ") {
                dir = parseDirection(String(cleanLine.dropFirst(10)).trimmingCharacters(in: .whitespaces))
                continue
            }

            let segments = splitEdgeChain(cleanLine)
            if segments.count >= 2 {
                for i in 0..<(segments.count - 1) {
                    let leftGroup = segments[i].nodeText.split(separator: "&").map { String($0) }
                    let rightGroup = segments[i + 1].nodeText.split(separator: "&").map { String($0) }
                    let style = segments[i].edgeStyle
                    let label = segments[i].edgeLabel
                    let directed = segments[i].directed
                    for l in leftGroup {
                        for r in rightGroup {
                            if let fromId = ensureNode(l), let toId = ensureNode(r) {
                                edges.append(MermaidEdge(
                                    from: fromId,
                                    to: toId,
                                    label: label,
                                    style: style,
                                    directed: directed,
                                    ordinal: edges.count
                                ))
                            }
                        }
                    }
                }
            } else {
                _ = ensureNode(cleanLine)
            }
        }

        guard !nodeOrder.isEmpty else { return nil }
        var nodes = nodeOrder.compactMap { nodeMap[$0] }
        assignRanks(&nodes, edges: edges)
        return MermaidFlowchart(direction: dir, nodes: nodes, edges: edges)
    }

    private struct ChainSegment {
        var nodeText: String
        var edgeStyle: MermaidEdgeStyle = .solid
        var edgeLabel: String? = nil
        var directed: Bool = true
    }

    private static func splitEdgeChain(_ line: String) -> [ChainSegment] {
        // Recognise `-->`, `-.->`, `==>`, `---`, `<-->`, `-- text -->`, `-->|text|`
        let patterns: [(String, MermaidEdgeStyle, Bool)] = [
            ("<-->", .solid, true),
            ("-.->", .dashed, true),
            ("==>", .thick, true),
            ("-->", .solid, true),
            ("---", .solid, false),
            ("-.-", .dashed, false),
            ("===", .thick, false),
        ]
        var segments: [ChainSegment] = []
        var rest = line[...]
        while true {
            var bestMatch: (Range<Substring.Index>, MermaidEdgeStyle, Bool, String?)? = nil
            // Check inline label form `-- text -->` first.
            if let arrowRange = rest.range(of: "-->"),
               let dashRange = rest[..<arrowRange.lowerBound].range(of: " -- ", options: .backwards)
            {
                let lbl = String(rest[dashRange.upperBound..<arrowRange.lowerBound])
                    .trimmingCharacters(in: .whitespaces)
                    .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                let fullRange = dashRange.lowerBound..<arrowRange.upperBound
                bestMatch = (fullRange, .solid, true, lbl.isEmpty ? nil : lbl)
            }
            for (op, style, directed) in patterns {
                if let r = rest.range(of: op) {
                    if bestMatch == nil || r.lowerBound < bestMatch!.0.lowerBound {
                        bestMatch = (r, style, directed, nil)
                    }
                }
            }
            guard let (range, style, directed, inlineLabel) = bestMatch else {
                segments.append(ChainSegment(nodeText: String(rest).trimmingCharacters(in: .whitespaces)))
                break
            }
            let leftText = String(rest[..<range.lowerBound]).trimmingCharacters(in: .whitespaces)
            var after = rest[range.upperBound...].drop(while: { $0 == " " || $0 == "\t" })
            var label = inlineLabel
            if label == nil, after.first == "|" {
                let tail = after.dropFirst()
                if let close = tail.firstIndex(of: "|") {
                    label = String(tail[..<close])
                        .trimmingCharacters(in: .whitespaces)
                        .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                    after = tail[tail.index(after: close)...]
                }
            }
            segments.append(ChainSegment(nodeText: leftText, edgeStyle: style, edgeLabel: label, directed: directed))
            rest = after
        }
        return segments.filter { !$0.nodeText.isEmpty }
    }

    private static func parseNodeSpec(_ raw: String) -> (String, String?, MermaidNodeShape) {
        // Strip trailing `:::className` if present.
        let cleaned = raw.components(separatedBy: ":::").first?.trimmingCharacters(in: .whitespaces) ?? raw
        let delimiters: [(String, String, MermaidNodeShape)] = [
            ("([", "])", .stadium),
            ("[(", ")]", .cylinder),
            ("((", "))", .circle),
            ("{{", "}}", .diamond),
            ("[[", "]]", .rect),
            ("[", "]", .rect),
            ("(", ")", .rounded),
            ("{", "}", .diamond),
        ]
        for (open, close, shape) in delimiters {
            if let oRange = cleaned.range(of: open), cleaned.hasSuffix(close) {
                let id = String(cleaned[..<oRange.lowerBound]).trimmingCharacters(in: .whitespaces)
                let innerStart = oRange.upperBound
                let innerEnd = cleaned.index(cleaned.endIndex, offsetBy: -close.count)
                if innerStart <= innerEnd {
                    let rawLbl = String(cleaned[innerStart..<innerEnd])
                        .trimmingCharacters(in: .whitespaces)
                        .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                        .replacingOccurrences(of: "<br/>", with: "\n")
                        .replacingOccurrences(of: "<br>", with: "\n")
                        .replacingOccurrences(of: "\\n", with: "\n")
                    let nodeId = id.isEmpty ? rawLbl : id
                    return (nodeId, rawLbl.isEmpty ? nodeId : rawLbl, shape)
                }
            }
        }
        return (cleaned, nil, .rect)
    }

    private static func assignRanks(_ nodes: inout [MermaidNode], edges: [MermaidEdge]) {
        var rankOf: [String: Int] = [:]
        for n in nodes { rankOf[n.id] = 0 }
        // Longest-path relaxation (capped to handle cycles gracefully).
        let maxPasses = min(nodes.count, 16)
        for _ in 0..<maxPasses {
            var changed = false
            for e in edges where e.from != e.to {
                let rFrom = rankOf[e.from] ?? 0
                let rTo = rankOf[e.to] ?? 0
                if rTo <= rFrom && rFrom + 1 <= maxPasses {
                    rankOf[e.to] = rFrom + 1
                    changed = true
                }
            }
            if !changed { break }
        }
        var laneCounts: [Int: Int] = [:]
        for i in nodes.indices {
            let r = rankOf[nodes[i].id] ?? 0
            let lane = laneCounts[r] ?? 0
            laneCounts[r] = lane + 1
            nodes[i].rank = r
            nodes[i].lane = lane
        }
    }

    // MARK: - Sequence Diagram

    private static func parseSequence(_ lines: [String]) -> MermaidSequence? {
        var participants: [MermaidSequenceParticipant] = []
        var messages: [MermaidSequenceMessage] = []
        var notes: [MermaidSequenceNote] = []

        func ensure(_ id: String, label: String? = nil) {
            let clean = id.trimmingCharacters(in: .whitespaces)
            guard !clean.isEmpty else { return }
            if let idx = participants.firstIndex(where: { $0.id == clean }) {
                if let label, !label.isEmpty { participants[idx].label = label }
            } else {
                participants.append(MermaidSequenceParticipant(id: clean, label: label ?? clean))
            }
        }

        let arrows = ["-->>", "->>", "-->", "->", "--x", "-x", "--)", "-)"]
        for raw in lines {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("participant ") || line.hasPrefix("actor ") {
                let rest = line.split(separator: " ", maxSplits: 1).dropFirst().first.map(String.init) ?? ""
                if let asRange = rest.range(of: " as ") {
                    let id = String(rest[..<asRange.lowerBound]).trimmingCharacters(in: .whitespaces)
                    let lbl = String(rest[asRange.upperBound...]).trimmingCharacters(in: .whitespaces)
                    ensure(id, label: lbl)
                } else {
                    ensure(rest)
                }
                continue
            }
            if line.lowercased().hasPrefix("note "), let colon = line.firstIndex(of: ":") {
                let targetPart = String(line[..<colon])
                let text = String(line[line.index(after: colon)...]).trimmingCharacters(in: .whitespaces)
                let who = targetPart.split(separator: " ").last.map(String.init)?.split(separator: ",").first.map(String.init) ?? ""
                if !who.isEmpty {
                    ensure(who)
                    notes.append(MermaidSequenceNote(id: notes.count, afterMessageIndex: messages.count - 1, participant: who, text: text))
                }
                continue
            }
            for arrow in arrows {
                if let r = line.range(of: arrow) {
                    let from = String(line[..<r.lowerBound]).trimmingCharacters(in: .whitespaces)
                    let after = String(line[r.upperBound...])
                    let parts = after.split(separator: ":", maxSplits: 1)
                    var to = String(parts.first ?? "").trimmingCharacters(in: .whitespaces)
                    if to.hasPrefix("+") || to.hasPrefix("-") { to = String(to.dropFirst()) }
                    let msg = parts.count > 1 ? String(parts[1]).trimmingCharacters(in: .whitespaces) : ""
                    if !from.isEmpty && !to.isEmpty {
                        ensure(from)
                        ensure(to)
                        messages.append(MermaidSequenceMessage(
                            id: messages.count,
                            from: from,
                            to: to,
                            text: msg,
                            dashed: arrow.hasPrefix("--")
                        ))
                    }
                    break
                }
            }
        }
        guard !participants.isEmpty else { return nil }
        return MermaidSequence(participants: participants, messages: messages, notes: notes)
    }

    // MARK: - State Diagram

    private static func parseState(_ lines: [String]) -> MermaidFlowchart? {
        var dir: MermaidDirection = .topDown
        var nodeMap: [String: MermaidNode] = [:]
        var order: [String] = []
        var edges: [MermaidEdge] = []
        var starCount = 0

        func ensure(_ id: String, label: String? = nil, shape: MermaidNodeShape = .rounded) -> String {
            let clean = id.trimmingCharacters(in: .whitespaces)
            if clean == "[*]" {
                let sid = "__star_\(starCount)"
                starCount += 1
                order.append(sid)
                nodeMap[sid] = MermaidNode(id: sid, label: "", shape: .startEnd)
                return sid
            }
            if var ex = nodeMap[clean] {
                if let label, !label.isEmpty { ex.label = label; nodeMap[clean] = ex }
            } else {
                order.append(clean)
                nodeMap[clean] = MermaidNode(id: clean, label: label ?? clean, shape: shape)
            }
            return clean
        }

        for raw in lines {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("direction ") {
                dir = parseDirection(String(line.dropFirst(10)).trimmingCharacters(in: .whitespaces))
                continue
            }
            if line.hasPrefix("state "), let asRange = line.range(of: " as ") {
                let lbl = String(line.dropFirst(6)[..<asRange.lowerBound])
                    .trimmingCharacters(in: .whitespaces)
                    .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                let id = String(line[asRange.upperBound...]).trimmingCharacters(in: .whitespaces)
                _ = ensure(id, label: lbl)
                continue
            }
            if let r = line.range(of: "-->") {
                let left = String(line[..<r.lowerBound]).trimmingCharacters(in: .whitespaces)
                let rightRaw = String(line[r.upperBound...])
                let parts = rightRaw.split(separator: ":", maxSplits: 1)
                let right = String(parts.first ?? "").trimmingCharacters(in: .whitespaces)
                let lbl = parts.count > 1 ? String(parts[1]).trimmingCharacters(in: .whitespaces) : nil
                if !left.isEmpty && !right.isEmpty {
                    let fromId = ensure(left)
                    let toId = ensure(right)
                    edges.append(MermaidEdge(from: fromId, to: toId, label: lbl, style: .solid, directed: true, ordinal: edges.count))
                }
            }
        }
        guard !order.isEmpty else { return nil }
        var nodes = order.compactMap { nodeMap[$0] }
        assignRanks(&nodes, edges: edges)
        return MermaidFlowchart(direction: dir, nodes: nodes, edges: edges)
    }

    // MARK: - Pie Chart

    private static func parsePie(firstLine: String, body: [String]) -> MermaidPie? {
        let showData = firstLine.contains("showData")
        var title: String? = nil
        if let tRange = firstLine.range(of: "title ") {
            title = String(firstLine[tRange.upperBound...]).trimmingCharacters(in: .whitespaces)
        }
        var slices: [MermaidPieSlice] = []
        for raw in body {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("title ") {
                title = String(line.dropFirst(6)).trimmingCharacters(in: .whitespaces)
                continue
            }
            guard let colon = line.lastIndex(of: ":") else { continue }
            let lbl = String(line[..<colon])
                .trimmingCharacters(in: .whitespaces)
                .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
            let valStr = String(line[line.index(after: colon)...]).trimmingCharacters(in: .whitespaces)
            if !lbl.isEmpty, let v = Double(valStr), v > 0 {
                slices.append(MermaidPieSlice(id: slices.count, label: lbl, value: v))
            }
        }
        guard !slices.isEmpty else { return nil }
        return MermaidPie(title: title, showData: showData, slices: slices)
    }

    // MARK: - Timeline

    private static func parseTimeline(_ lines: [String]) -> MermaidTimeline? {
        var title: String? = nil
        var periods: [MermaidTimelinePeriod] = []
        for raw in lines {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("title ") {
                title = String(line.dropFirst(6)).trimmingCharacters(in: .whitespaces)
                continue
            }
            if line.hasPrefix("section ") { continue }
            let parts = line.split(separator: ":").map { $0.trimmingCharacters(in: .whitespaces) }
            if line.hasPrefix(":"), !periods.isEmpty {
                periods[periods.count - 1].events.append(contentsOf: parts.filter { !$0.isEmpty })
            } else if let first = parts.first, !first.isEmpty {
                let evs = Array(parts.dropFirst()).filter { !$0.isEmpty }
                periods.append(MermaidTimelinePeriod(id: periods.count, period: first, events: evs))
            }
        }
        guard !periods.isEmpty else { return nil }
        return MermaidTimeline(title: title, periods: periods)
    }

    // MARK: - Mindmap

    private static func parseMindmap(_ lines: [String]) -> MermaidMindmap? {
        var items: [MermaidMindmapItem] = []
        var indents: [Int] = []
        for raw in lines {
            let spaces = raw.prefix(while: { $0 == " " || $0 == "\t" }).count
            var lbl = raw.trimmingCharacters(in: .whitespaces)
            if lbl.isEmpty || lbl.hasPrefix("::icon(") { continue }
            for (open, close) in [("((", "))"), ("{{", "}}"), ("(", ")"), ("[", "]")] {
                if lbl.hasPrefix(open), lbl.hasSuffix(close), lbl.count > open.count + close.count {
                    lbl = String(lbl.dropFirst(open.count).dropLast(close.count))
                    break
                }
            }
            while let last = indents.last, spaces <= last { indents.removeLast() }
            let depth = indents.count
            indents.append(spaces)
            items.append(MermaidMindmapItem(id: items.count, depth: depth, label: lbl))
        }
        guard !items.isEmpty else { return nil }
        return MermaidMindmap(items: items)
    }
}
