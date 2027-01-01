import Foundation

// A small block-level Markdown parser for agent replies (CommonMark/GFM
// flavoured, lenient). It splits the source into blocks; inline syntax
// (emphasis, code spans, links) is left in each block's text for
// `AttributedString(markdown:)` to interpret. Pure Foundation, so it can be
// unit-tested off-device.
//
// Every line is visited a bounded number of times per nesting level, so
// re-parsing a reply on each streamed chunk stays cheap.

/// One block of a Markdown document. Text payloads are inline Markdown.
enum MarkdownBlock: Equatable {
    case heading(level: Int, text: String)
    /// Soft line breaks are joined with a space; hard breaks (two trailing
    /// spaces or a trailing backslash) become "\n".
    case paragraph(String)
    /// `closed` is false while a fence is still open (a reply streaming in).
    case code(language: String?, code: String, closed: Bool)
    case quote([MarkdownBlock])
    /// GitHub-style callout (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`).
    case callout(kind: MarkdownCalloutKind, blocks: [MarkdownBlock])
    /// Collapsible `<details><summary>...</summary>...</details>` block.
    case details(summary: String, blocks: [MarkdownBlock], defaultOpen: Bool)
    /// Interactive checkable steps fence (```` ```steps ```` / ```` ```checklist ````).
    case steps(title: String?, items: [MarkdownStepItem], raw: String, closed: Bool)
    /// Tappable follow-up quick-reply chips (```` ```chips ```` / ```` ```actions ````).
    case chips([MarkdownQuickChip], closed: Bool)
    /// Key-value / metric summary card (```` ```summary ```` / ```` ```metrics ```` / ```` ```kv ````).
    case summary(title: String?, rows: [MarkdownSummaryRow], raw: String, closed: Bool)
    /// Option / trade-off comparison cards (```` ```compare ```` / ```` ```options ````).
    case compare(options: [MarkdownCompareOption], raw: String, closed: Bool)
    /// Native Mermaid diagram (```` ```mermaid ````).
    case mermaid(source: String, closed: Bool)
    case list(MarkdownList)
    case table(MarkdownTable)
    case rule
}

enum MarkdownCalloutKind: String, Equatable {
    case note, tip, important, warning, caution

    var title: String {
        switch self {
        case .note: return "Note"
        case .tip: return "Tip"
        case .important: return "Important"
        case .warning: return "Warning"
        case .caution: return "Caution"
        }
    }
}

struct MarkdownStepItem: Equatable {
    var title: String
    var detail: String? = nil
    var defaultDone: Bool = false
}

struct MarkdownQuickChip: Equatable {
    var label: String
    var prompt: String
}

enum MarkdownSummaryTone: Equatable {
    case neutral, ok, warn, danger, accent
}

struct MarkdownSummaryRow: Equatable {
    var key: String
    var value: String
    var badge: String? = nil
    var tone: MarkdownSummaryTone = .neutral
}

enum MarkdownComparePointKind: Equatable {
    case pro, con, note
}

struct MarkdownComparePoint: Equatable {
    var kind: MarkdownComparePointKind
    var text: String
}

struct MarkdownCompareOption: Equatable {
    var title: String
    var recommended: Bool
    var summary: String? = nil
    var points: [MarkdownComparePoint]
}

struct MarkdownList: Equatable {
    var ordered: Bool
    /// The first item's number (ordered lists only).
    var start: Int
    var items: [MarkdownListItem]
}

struct MarkdownListItem: Equatable {
    /// `nil` for a plain item; otherwise a task item, checked or not.
    var task: Bool?
    var blocks: [MarkdownBlock]
}

enum MarkdownColumnAlignment: Equatable {
    case none, left, center, right
}

struct MarkdownTable: Equatable {
    var alignments: [MarkdownColumnAlignment]
    var header: [String]
    /// Every row has exactly `header.count` cells.
    var rows: [[String]]

    /// The table written as Markdown again (what its Copy button copies):
    /// one line per row, cells as they were written, columns aligned as
    /// they were.
    var markdown: String {
        func line(_ cells: [String]) -> String {
            "| " + cells.joined(separator: " | ") + " |"
        }
        var rule: [String] = []
        for c in header.indices {
            switch c < alignments.count ? alignments[c] : .none {
            case .left: rule.append(":---")
            case .center: rule.append(":---:")
            case .right: rule.append("---:")
            case .none: rule.append("---")
            }
        }
        return ([line(header), line(rule)] + rows.map(line)).joined(separator: "\n")
    }
}

/// A parsed reply: its blocks, each heading's Markdown section, and stable
/// cross-platform block ordinals (`section:N`, `table:N`, `fence:N`) matching
/// Desktop's `mdcopy` & Rune fence indices so pinned sections resolve identically.
struct MarkdownDocument: Equatable {
    var blocks: [MarkdownBlock]
    var sections: [Int: String] = [:]
    var sectionOrdinals: [Int: Int] = [:]
    var tableOrdinals: [Int: Int] = [:]
    var fenceOrdinals: [Int: Int] = [:]
}

enum MarkdownParser {
    /// Parse `text` into blocks. With `streaming`, inline markers left open
    /// at the very end (`**`, `~~`, a code span) are closed so the partial
    /// reply does not flash raw syntax.
    ///
    /// With `hardBreaks`, a line break inside a paragraph stays a line break
    /// (a message someone typed) instead of becoming a space.
    static func parse(_ text: String, streaming: Bool = false, hardBreaks: Bool = false) -> [MarkdownBlock] {
        var blocks = parseBlocks(splitLines(text), hard: hardBreaks)
        if streaming, !blocks.isEmpty {
            closeLast(&blocks)
        }
        return blocks
    }

    /// `parse`, with each heading's section (see `MarkdownDocument`). A
    /// section that the end of a reply still streaming in may add to has
    /// none yet.
    static func document(_ text: String, streaming: Bool = false) -> MarkdownDocument {
        let lines = splitLines(text)
        var starts: [Int] = []
        var blocks = parseBlocks(lines, hard: false, starts: &starts)
        var heads: [(block: Int, level: Int)] = []
        var sectionOrdinals: [Int: Int] = [:]
        var tableOrdinals: [Int: Int] = [:]
        var fenceOrdinals: [Int: Int] = [:]
        var secOrd = 0
        var tblOrd = 0
        var fenceOrd = 0
        for (i, b) in blocks.enumerated() {
            switch b {
            case let .heading(level, _):
                heads.append((i, level))
                sectionOrdinals[i] = secOrd
                secOrd += 1
            case .table:
                tableOrdinals[i] = tblOrd
                tblOrd += 1
            case .code, .mermaid, .steps, .chips, .summary, .compare:
                fenceOrdinals[i] = fenceOrd
                fenceOrd += 1
            default:
                break
            }
        }
        var sections: [Int: String] = [:]
        for (n, h) in heads.enumerated() where h.block < starts.count {
            var end = lines.count
            var open = true
            for next in heads[(n + 1)...] where next.level <= h.level && next.block < starts.count {
                end = starts[next.block]
                open = false
                break
            }
            if streaming && open { continue }
            var body = Array(lines[starts[h.block]..<max(end, starts[h.block])])
            while let last = body.last, isBlank(last) { body.removeLast() }
            sections[h.block] = body.joined(separator: "\n")
        }
        if streaming, !blocks.isEmpty {
            closeLast(&blocks)
        }
        return MarkdownDocument(
            blocks: blocks,
            sections: sections,
            sectionOrdinals: sectionOrdinals,
            tableOrdinals: tableOrdinals,
            fenceOrdinals: fenceOrdinals
        )
    }

    /// A message someone typed, for drawing as Markdown with every word
    /// still there. `<div>`, `</b>` or `<!-- x -->` in running text is HTML
    /// to Markdown, which may draw nothing for it; here the `<` is escaped,
    /// so the tag shows as typed. Code (fenced, or between backticks) and
    /// `<https://…>` links are left as they are.
    static func keepTags(_ text: String) -> String {
        guard text.contains("<") else { return text }
        var out: [String] = []
        var open: Fence?
        let lines = text.split(omittingEmptySubsequences: false) { $0 == "\n" || $0 == "\r\n" || $0 == "\r" }
        for raw in lines {
            let line = String(raw)
            if let f = open {
                if isFenceClose(line, f) { open = nil }
                out.append(line)
            } else if let f = fenceOpen(line) {
                open = f
                out.append(line)
            } else {
                out.append(escapeTags(line))
            }
        }
        return out.joined(separator: "\n")
    }

    private static func escapeTags(_ line: String) -> String {
        guard line.contains("<") else { return line }
        let c = Array(line)
        var out = ""
        // The run of backticks that opened the code span we are in.
        var ticks = 0
        var i = 0
        while i < c.count {
            if c[i] == "`" {
                var n = 0
                while i + n < c.count, c[i + n] == "`" { n += 1 }
                out += String(repeating: "`", count: n)
                if ticks == 0 {
                    // A span only if the same run closes it later in the line.
                    if hasRun(c, from: i + n, of: n) { ticks = n }
                } else if ticks == n {
                    ticks = 0
                }
                i += n
                continue
            }
            if c[i] == "<", ticks == 0, i + 1 < c.count, isTagStart(c[i + 1]), !isAutolink(c, i) {
                out += "\\<"
            } else {
                out.append(c[i])
            }
            i += 1
        }
        return out
    }

    private static func isTagStart(_ ch: Character) -> Bool {
        (ch.isASCII && ch.isLetter) || ch == "/" || ch == "!" || ch == "?"
    }

    /// `<https://example.com>` or `<me@example.com>` at `at`.
    private static func isAutolink(_ c: [Character], _ at: Int) -> Bool {
        guard let close = c[(at + 1)...].firstIndex(of: ">") else { return false }
        let inside = String(c[(at + 1)..<close])
        if inside.contains(where: { $0 == " " || $0 == "\t" }) { return false }
        return inside.contains("://") || inside.contains("@") || inside.hasPrefix("mailto:")
    }

    /// Whether `c` has a run of exactly `n` backticks at or after `from`.
    private static func hasRun(_ c: [Character], from: Int, of n: Int) -> Bool {
        var i = from
        while i < c.count {
            if c[i] == "`" {
                let start = i
                while i < c.count, c[i] == "`" { i += 1 }
                if i - start == n { return true }
            } else {
                i += 1
            }
        }
        return false
    }

    /// Agent text is untrusted: only web and mail links may be opened.
    static func isAllowedLink(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased() else { return false }
        return scheme == "http" || scheme == "https" || scheme == "mailto"
    }

    /// Close a code span, `**` or `~~` left open at the end of `s`.
    static func closingDanglingInline(_ s: String) -> String {
        let chars = Array(s)
        var i = 0
        var codeRun = 0          // length of the open code span's backtick run
        var strong = false
        var strike = false
        while i < chars.count {
            let c = chars[i]
            if c == "\\" && codeRun == 0 {
                i += 2
                continue
            }
            if c == "`" {
                var n = 0
                while i < chars.count && chars[i] == "`" { n += 1; i += 1 }
                if codeRun == 0 { codeRun = n } else if n == codeRun { codeRun = 0 }
                continue
            }
            if codeRun == 0 && i + 1 < chars.count && chars[i + 1] == c && (c == "*" || c == "_" || c == "~") {
                var n = 0
                while i < chars.count && chars[i] == c { n += 1; i += 1 }
                if n >= 2 {
                    if c == "~" { strike.toggle() } else if c == "*" { strong.toggle() }
                }
                continue
            }
            i += 1
        }
        var out = s
        if codeRun > 0 {
            out += String(repeating: "`", count: codeRun)
        } else {
            // A trailing opener with nothing after it is dropped, not closed.
            if strong {
                if out.hasSuffix("**") { out.removeLast(2) } else { out += "**" }
            }
            if strike {
                if out.hasSuffix("~~") { out.removeLast(2) } else { out += "~~" }
            }
        }
        return out
    }

    // MARK: - Lines

    private static func splitLines(_ text: String) -> [String] {
        var lines: [String] = []
        // "\r\n" is a single Character, so match it explicitly.
        let parts = text.split(omittingEmptySubsequences: false) { $0 == "\n" || $0 == "\r\n" || $0 == "\r" }
        for raw in parts {
            lines.append(expandLeadingTabs(raw))
        }
        return lines
    }

    private static func expandLeadingTabs(_ line: Substring) -> String {
        guard line.first == "\t" || (line.first == " " && line.contains("\t")) else { return String(line) }
        var col = 0
        var idx = line.startIndex
        while idx < line.endIndex {
            let c = line[idx]
            if c == " " { col += 1 } else if c == "\t" { col += 4 - col % 4 } else { break }
            idx = line.index(after: idx)
        }
        return String(repeating: " ", count: col) + line[idx...]
    }

    private static func leadingSpaces(_ line: String) -> Int {
        var n = 0
        for c in line.utf8 {
            if c == 0x20 { n += 1 } else { break }
        }
        return n
    }

    private static func isBlank(_ line: String) -> Bool {
        line.allSatisfy { $0 == " " || $0 == "\t" }
    }

    private static func stripIndent(_ line: String, _ n: Int) -> String {
        let k = min(n, leadingSpaces(line))
        return k == 0 ? line : String(line.dropFirst(k))
    }

    private static func trimmedLeading(_ line: String) -> Substring {
        line.drop { $0 == " " || $0 == "\t" }
    }

    private static func trimmed(_ s: Substring) -> String {
        s.trimmingCharacters(in: .whitespaces)
    }

    // MARK: - Block recognisers

    private struct Fence {
        var char: Character
        var count: Int
        var indent: Int
        var language: String?
    }

    private static func fenceOpen(_ line: String) -> Fence? {
        let indent = leadingSpaces(line)
        let t = line.dropFirst(indent)
        guard let c = t.first, c == "`" || c == "~" else { return nil }
        let run = t.prefix { $0 == c }.count
        guard run >= 3 else { return nil }
        let info = trimmed(t.dropFirst(run))
        if c == "`" && info.contains("`") { return nil }
        let lang = info.split(whereSeparator: { $0 == " " || $0 == "\t" }).first.map(String.init)
        return Fence(char: c, count: run, indent: indent, language: lang)
    }

    private static func isFenceClose(_ line: String, _ f: Fence) -> Bool {
        let t = trimmedLeading(line)
        let run = t.prefix { $0 == f.char }.count
        return run >= f.count && trimmed(t.dropFirst(run)).isEmpty
    }

    private static func heading(_ line: String) -> (Int, String)? {
        let t = trimmedLeading(line)
        let level = t.prefix { $0 == "#" }.count
        guard level >= 1 && level <= 6 else { return nil }
        let rest = t.dropFirst(level)
        guard rest.isEmpty || rest.first == " " || rest.first == "\t" else { return nil }
        var text = trimmed(rest)
        // Optional closing sequence: "## Title ##".
        if let lastNonHash = text.lastIndex(where: { $0 != "#" }) {
            let tail = text[text.index(after: lastNonHash)...]
            if !tail.isEmpty && (text[lastNonHash] == " " || text[lastNonHash] == "\t") {
                text = trimmed(text[...lastNonHash])
            }
        } else {
            text = ""
        }
        return (level, text)
    }

    private static func isRule(_ line: String) -> Bool {
        let t = trimmedLeading(line)
        guard let c = t.first, c == "-" || c == "*" || c == "_" else { return false }
        var n = 0
        for ch in t {
            if ch == c { n += 1 } else if ch != " " && ch != "\t" { return false }
        }
        return n >= 3
    }

    /// `===` / `---` under a paragraph (at least three, to avoid flashing a
    /// heading while a list item streams in).
    private static func setextLevel(_ line: String) -> Int? {
        let t = trimmed(trimmedLeading(line)[...])
        guard t.count >= 3, let c = t.first, c == "=" || c == "-" else { return nil }
        guard t.allSatisfy({ $0 == c }) else { return nil }
        return c == "=" ? 1 : 2
    }

    private static func isQuote(_ line: String) -> Bool {
        trimmedLeading(line).first == ">"
    }

    private struct ListMarker {
        var ordered: Bool
        var number: Int
        var indent: Int
        var contentIndent: Int
        var content: String
    }

    private static func listMarker(_ line: String) -> ListMarker? {
        let indent = leadingSpaces(line)
        let t = line.dropFirst(indent)
        guard let first = t.first else { return nil }
        var ordered = false
        var number = 1
        var width = 0
        if first == "-" || first == "*" || first == "+" {
            width = 1
        } else if first.isASCII && first.isNumber {
            let digits = t.prefix { $0.isASCII && $0.isNumber }
            guard digits.count <= 9 else { return nil }
            let after = t.dropFirst(digits.count)
            guard let d = after.first, d == "." || d == ")" else { return nil }
            ordered = true
            number = Int(digits) ?? 1
            width = digits.count + 1
        } else {
            return nil
        }
        let rest = t.dropFirst(width)
        if rest.isEmpty {
            return ListMarker(ordered: ordered, number: number, indent: indent,
                              contentIndent: indent + width + 1, content: "")
        }
        guard rest.first == " " || rest.first == "\t" else { return nil }
        let spaces = rest.prefix { $0 == " " }.count
        let content = rest.drop { $0 == " " || $0 == "\t" }
        let pad = (spaces >= 1 && spaces <= 4 && !content.isEmpty) ? spaces : 1
        return ListMarker(ordered: ordered, number: number, indent: indent,
                          contentIndent: indent + width + pad, content: String(content))
    }

    /// A list item may interrupt a paragraph only if it has content and, if
    /// ordered, starts at 1 (CommonMark), so "in 2023. Then" stays text.
    private static func listCanInterrupt(_ m: ListMarker) -> Bool {
        !m.content.isEmpty && (!m.ordered || m.number == 1)
    }

    private static func splitRow(_ line: String) -> [String] {
        var s = trimmed(line[...])
        if s.hasPrefix("|") { s.removeFirst() }
        if s.hasSuffix("|") && !s.hasSuffix("\\|") { s.removeLast() }
        var cells: [String] = []
        var cur = ""
        var escaped = false
        for c in s {
            if escaped {
                cur.append(c)
                escaped = false
            } else if c == "\\" {
                cur.append(c)
                escaped = true
            } else if c == "|" {
                cells.append(trimmed(cur[...]))
                cur = ""
            } else {
                cur.append(c)
            }
        }
        cells.append(trimmed(cur[...]))
        return cells
    }

    private static func delimiterRow(_ line: String) -> [MarkdownColumnAlignment]? {
        guard line.contains("|") || line.contains("-") else { return nil }
        let t = trimmed(line[...])
        guard t.allSatisfy({ $0 == "|" || $0 == "-" || $0 == ":" || $0 == " " || $0 == "\t" }),
              t.contains("-") else { return nil }
        var out: [MarkdownColumnAlignment] = []
        for cell in splitRow(line) {
            guard !cell.isEmpty else { return nil }
            let left = cell.hasPrefix(":")
            let right = cell.hasSuffix(":")
            let dashes = cell.drop { $0 == ":" }.reversed().drop { $0 == ":" }
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            out.append(left && right ? .center : right ? .right : left ? .left : .none)
        }
        return out
    }

    /// Whether `lines[i]` starts a table (header row plus delimiter row).
    private static func tableStart(_ lines: [String], _ i: Int) -> [MarkdownColumnAlignment]? {
        guard i + 1 < lines.count, lines[i].contains("|"), lines[i + 1].contains("|") else { return nil }
        guard let aligns = delimiterRow(lines[i + 1]) else { return nil }
        return splitRow(lines[i]).count == aligns.count ? aligns : nil
    }

    /// A line that starts some block other than a paragraph (ends lazy
    /// continuation and interrupts paragraphs).
    private static func startsBlock(_ line: String) -> Bool {
        if fenceOpen(line) != nil || heading(line) != nil || isRule(line) || isQuote(line) { return true }
        if let m = listMarker(line), listCanInterrupt(m) { return true }
        return false
    }

    // MARK: - Block parsing

    private static func parseBlocks(_ lines: [String], hard: Bool) -> [MarkdownBlock] {
        var starts: [Int] = []
        return parseBlocks(lines, hard: hard, starts: &starts)
    }

    /// `starts` gets, for each block returned, the index of the line it
    /// starts on. `hard`: line breaks inside paragraphs are kept.
    private static func parseBlocks(_ lines: [String], hard: Bool, starts: inout [Int]) -> [MarkdownBlock] {
        var out: [MarkdownBlock] = []
        var blockStarts: [Int] = []
        var para: [String] = []
        var paraStart = 0
        var i = 0

        func flush() {
            if !para.isEmpty {
                out.append(.paragraph(joinParagraph(para, hard: hard)))
                blockStarts.append(paraStart)
                para.removeAll()
            }
        }
        defer { starts = blockStarts }

        while i < lines.count {
            let line = lines[i]
            if isBlank(line) {
                flush()
                i += 1
                continue
            }
            if let fence = fenceOpen(line) {
                flush()
                blockStarts.append(i)
                i = parseFence(lines, i, fence, into: &out)
                continue
            }
            if let h = heading(line) {
                flush()
                out.append(.heading(level: h.0, text: h.1))
                blockStarts.append(i)
                i += 1
                continue
            }
            if !para.isEmpty, let level = setextLevel(line) {
                let text = joinParagraph(para, hard: hard)
                para.removeAll()
                out.append(.heading(level: level, text: text))
                blockStarts.append(paraStart)
                i += 1
                continue
            }
            if isRule(line) {
                flush()
                out.append(.rule)
                blockStarts.append(i)
                i += 1
                continue
            }
            if isQuote(line) {
                flush()
                blockStarts.append(i)
                i = parseQuote(lines, i, hard: hard, into: &out)
                continue
            }
            if !hard, let nextIdx = parseDetails(lines, i, into: &out) {
                flush()
                blockStarts.append(i)
                i = nextIdx
                continue
            }
            if let m = listMarker(line), para.isEmpty || listCanInterrupt(m) {
                flush()
                blockStarts.append(i)
                i = parseList(lines, i, m, hard: hard, into: &out)
                continue
            }
            if let aligns = tableStart(lines, i) {
                flush()
                blockStarts.append(i)
                i = parseTable(lines, i, aligns, into: &out)
                continue
            }
            if para.isEmpty { paraStart = i }
            para.append(line)
            i += 1
        }
        flush()
        return out
    }

    private static func joinParagraph(_ lines: [String], hard keepBreaks: Bool) -> String {
        var s = ""
        for (k, raw) in lines.enumerated() {
            var line = String(trimmedLeading(raw))
            var hard = false
            if line.hasSuffix("  ") {
                hard = true
            }
            while line.last == " " || line.last == "\t" { line.removeLast() }
            if line.hasSuffix("\\") && !line.hasSuffix("\\\\") {
                hard = true
                line.removeLast()
            }
            s += line
            if k < lines.count - 1 {
                s += hard || keepBreaks ? "\n" : " "
            }
        }
        return s
    }

    private static func parseFence(_ lines: [String], _ start: Int, _ f: Fence,
                                   into out: inout [MarkdownBlock]) -> Int {
        var body: [String] = []
        var j = start + 1
        var closed = false
        while j < lines.count {
            if isFenceClose(lines[j], f) {
                closed = true
                j += 1
                break
            }
            body.append(stripIndent(lines[j], f.indent))
            j += 1
        }
        if !closed {
            // Still streaming: hide a half-typed closing fence and the
            // empty line after the last newline.
            if let last = body.last {
                let t = trimmedLeading(last)
                if !t.isEmpty && t.allSatisfy({ $0 == f.char }) { body.removeLast() }
            }
            while let last = body.last, isBlank(last) { body.removeLast() }
        }
        let joined = body.joined(separator: "\n")
        let langLower = f.language?.lowercased()
        switch langLower {
        case "mermaid":
            out.append(.mermaid(source: joined, closed: closed))
        case "steps", "checklist":
            let parsed = parseSteps(joined)
            if !parsed.items.isEmpty {
                out.append(.steps(title: parsed.title, items: parsed.items, raw: "```steps\n\(joined)\n```", closed: closed))
            } else {
                out.append(.code(language: f.language, code: joined, closed: closed))
            }
        case "chips", "actions", "replies":
            let chips = parseChips(joined)
            if !chips.isEmpty || !closed {
                out.append(.chips(chips, closed: closed))
            }
        case "summary", "metrics", "kv":
            let parsed = parseSummary(joined)
            if !parsed.rows.isEmpty {
                out.append(.summary(title: parsed.title, rows: parsed.rows, raw: "```summary\n\(joined)\n```", closed: closed))
            } else {
                out.append(.code(language: f.language, code: joined, closed: closed))
            }
        case "compare", "options":
            let opts = parseCompare(joined)
            if !opts.isEmpty {
                out.append(.compare(options: opts, raw: "```compare\n\(joined)\n```", closed: closed))
            } else {
                out.append(.code(language: f.language, code: joined, closed: closed))
            }
        default:
            out.append(.code(language: f.language, code: joined, closed: closed))
        }
        return j
    }

    private static func parseQuote(_ lines: [String], _ start: Int, hard: Bool,
                                   into out: inout [MarkdownBlock]) -> Int {
        var inner: [String] = []
        var j = start
        while j < lines.count {
            let line = lines[j]
            let t = trimmedLeading(line)
            if t.first == ">" {
                var rest = t.dropFirst()
                if rest.first == " " { rest = rest.dropFirst() }
                inner.append(expandLeadingTabs(rest))
            } else if !isBlank(line), let last = inner.last, !isBlank(last), !startsBlock(line) {
                inner.append(line)   // lazy continuation of a quoted paragraph
            } else {
                break
            }
            j += 1
        }
        // Detect GitHub-style callout alerts (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`).
        if let firstNonBlank = inner.firstIndex(where: { !isBlank($0) }) {
            let head = inner[firstNonBlank].trimmingCharacters(in: .whitespaces)
            let kindMap: [(String, MarkdownCalloutKind)] = [
                ("[!NOTE]", .note),
                ("[!TIP]", .tip),
                ("[!IMPORTANT]", .important),
                ("[!WARNING]", .warning),
                ("[!CAUTION]", .caution),
            ]
            if let (_, kind) = kindMap.first(where: { head.uppercased() == $0.0 }) {
                let remaining = Array(inner.dropFirst(firstNonBlank + 1))
                out.append(.callout(kind: kind, blocks: parseBlocks(remaining, hard: hard)))
                return j
            }
        }
        out.append(.quote(parseBlocks(inner, hard: hard)))
        return j
    }

    /// Parse `<details [open]><summary>Title</summary> ... </details>`.
    private static func parseDetails(_ lines: [String], _ start: Int, into out: inout [MarkdownBlock]) -> Int? {
        let head = lines[start].trimmingCharacters(in: .whitespaces)
        let lower = head.lowercased()
        guard lower.hasPrefix("<details"),
              lower == "<details>" || lower.hasPrefix("<details ")
        else { return nil }
        let defaultOpen = lower.contains("open")
        var summary = "Details"
        var bodyLines: [String] = []
        var j = start + 1
        // Handle single-line `<details><summary>Title</summary>` opening.
        if let sStart = head.range(of: "<summary>", options: .caseInsensitive),
           let sEnd = head.range(of: "</summary>", options: .caseInsensitive),
           sStart.upperBound <= sEnd.lowerBound
        {
            let title = String(head[sStart.upperBound..<sEnd.lowerBound]).trimmingCharacters(in: .whitespaces)
            if !title.isEmpty { summary = title }
            let after = String(head[sEnd.upperBound...]).trimmingCharacters(in: .whitespaces)
            if !after.isEmpty && !after.lowercased().hasPrefix("</details>") {
                bodyLines.append(after)
            }
            if lower.contains("</details>") {
                out.append(.details(summary: summary, blocks: parseBlocks(bodyLines, hard: false), defaultOpen: defaultOpen))
                return j
            }
        }
        var depth = 1
        while j < lines.count {
            let raw = lines[j]
            let t = raw.trimmingCharacters(in: .whitespaces)
            let tl = t.lowercased()
            if tl.hasPrefix("<details") {
                depth += 1
                bodyLines.append(raw)
            } else if tl.hasPrefix("</details>") {
                depth -= 1
                if depth == 0 {
                    j += 1
                    break
                }
                bodyLines.append(raw)
            } else if bodyLines.isEmpty, let sStart = t.range(of: "<summary>", options: .caseInsensitive) {
                if let sEnd = t.range(of: "</summary>", options: .caseInsensitive), sStart.upperBound <= sEnd.lowerBound {
                    let title = String(t[sStart.upperBound..<sEnd.lowerBound]).trimmingCharacters(in: .whitespaces)
                    if !title.isEmpty { summary = title }
                } else {
                    let title = String(t[sStart.upperBound...]).trimmingCharacters(in: .whitespaces)
                    if !title.isEmpty { summary = title }
                }
            } else {
                bodyLines.append(raw)
            }
            j += 1
        }
        out.append(.details(summary: summary, blocks: parseBlocks(bodyLines, hard: false), defaultOpen: defaultOpen))
        return j
    }

    // MARK: - Rich Fence Parsers (aligned with desktop/src/rich.rs)

    static func parseSteps(_ src: String) -> (title: String?, items: [MarkdownStepItem]) {
        var title: String? = nil
        var items: [MarkdownStepItem] = []
        for raw in splitLines(src) {
            let t = raw.trimmingCharacters(in: .whitespaces)
            if t.isEmpty { continue }
            if title == nil && items.isEmpty {
                if t.hasPrefix("#") {
                    let h = t.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces)
                    if !h.isEmpty { title = h; continue }
                }
                if let colon = t.firstIndex(of: ":") {
                    let k = String(t[..<colon]).trimmingCharacters(in: .whitespaces)
                    let v = String(t[t.index(after: colon)...]).trimmingCharacters(in: .whitespaces)
                    if k.lowercased() == "title" && !v.isEmpty {
                        title = v
                        continue
                    }
                }
            }
            let indented = raw.hasPrefix("  ") || raw.hasPrefix("\t")
            if indented && !looksLikeStepPrefix(t), !items.isEmpty {
                if let existing = items[items.count - 1].detail {
                    items[items.count - 1].detail = existing + "\n" + t
                } else {
                    items[items.count - 1].detail = t
                }
                continue
            }
            let (done, rest) = stripStepPrefix(t)
            if rest.isEmpty { continue }
            if let sep = rest.range(of: " :: ") ?? rest.range(of: " | ") {
                let head = String(rest[..<sep.lowerBound]).trimmingCharacters(in: .whitespaces)
                let tail = String(rest[sep.upperBound...]).trimmingCharacters(in: .whitespaces)
                items.append(MarkdownStepItem(title: head.isEmpty ? rest : head, detail: tail.isEmpty ? nil : tail, defaultDone: done))
            } else {
                items.append(MarkdownStepItem(title: rest, detail: nil, defaultDone: done))
            }
        }
        return (title, items)
    }

    private static func looksLikeStepPrefix(_ s: String) -> Bool {
        for p in ["- [ ]", "- [x]", "- [X]", "* [ ]", "* [x]", "* [X]", "[ ]", "[x]", "[X]", "- ", "* "] {
            if s.hasPrefix(p) { return true }
        }
        return stripOrderedPrefix(s) != nil
    }

    private static func stripOrderedPrefix(_ s: String) -> String? {
        let digits = s.prefix(while: { $0.isASCII && $0.isNumber })
        guard !digits.isEmpty && digits.count <= 4 else { return nil }
        let after = s.dropFirst(digits.count)
        guard after.first == "." || after.first == ")" else { return nil }
        let rest = after.dropFirst()
        guard rest.first == " " else { return nil }
        return String(rest.drop(while: { $0 == " " }))
    }

    private static func stripStepPrefix(_ s: String) -> (Bool, String) {
        for p in ["- [x] ", "- [X] ", "* [x] ", "* [X] ", "[x] ", "[X] "] {
            if s.hasPrefix(p) { return (true, String(s.dropFirst(p.count)).trimmingCharacters(in: .whitespaces)) }
        }
        for p in ["- [ ] ", "* [ ] ", "[ ] "] {
            if s.hasPrefix(p) { return (false, String(s.dropFirst(p.count)).trimmingCharacters(in: .whitespaces)) }
        }
        for p in ["- ", "* "] {
            if s.hasPrefix(p) { return (false, String(s.dropFirst(p.count)).trimmingCharacters(in: .whitespaces)) }
        }
        if let r = stripOrderedPrefix(s) {
            return (false, r.trimmingCharacters(in: .whitespaces))
        }
        return (false, s)
    }

    static func parseChips(_ src: String) -> [MarkdownQuickChip] {
        var out: [MarkdownQuickChip] = []
        for raw in splitLines(src) {
            var line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continue }
            if line.hasPrefix("- ") || line.hasPrefix("* ") {
                line = String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)
            } else if let r = stripOrderedPrefix(line) {
                line = r.trimmingCharacters(in: .whitespaces)
            }
            if line.isEmpty { continue }
            if let bar = line.firstIndex(of: "|") {
                let lbl = String(line[..<bar]).trimmingCharacters(in: .whitespaces)
                let prm = String(line[line.index(after: bar)...]).trimmingCharacters(in: .whitespaces)
                if !lbl.isEmpty && !prm.isEmpty {
                    out.append(MarkdownQuickChip(label: lbl, prompt: prm))
                } else {
                    out.append(MarkdownQuickChip(label: line, prompt: line))
                }
            } else {
                out.append(MarkdownQuickChip(label: line, prompt: line))
            }
            if out.count >= 8 { break }
        }
        return out
    }

    static func parseSummary(_ src: String) -> (title: String?, rows: [MarkdownSummaryRow]) {
        var title: String? = nil
        var rows: [MarkdownSummaryRow] = []
        for raw in splitLines(src) {
            var line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continue }
            if title == nil && rows.isEmpty {
                if line.hasPrefix("#") {
                    let h = line.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces)
                    if !h.isEmpty { title = h; continue }
                }
                if let colon = line.firstIndex(of: ":") {
                    let k = String(line[..<colon]).trimmingCharacters(in: .whitespaces)
                    let v = String(line[line.index(after: colon)...]).trimmingCharacters(in: .whitespaces)
                    if k.lowercased() == "title" && !v.isEmpty {
                        title = v
                        continue
                    }
                }
            }
            if line.hasPrefix("- ") || line.hasPrefix("* ") {
                line = String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)
            }
            guard let colon = line.firstIndex(of: ":") else { continue }
            let key = String(line[..<colon]).trimmingCharacters(in: .whitespaces)
            let rest = String(line[line.index(after: colon)...]).trimmingCharacters(in: .whitespaces)
            guard !key.isEmpty && !rest.isEmpty else { continue }
            let parts = rest.split(separator: "|", omittingEmptySubsequences: false)
                .map { String($0).trimmingCharacters(in: .whitespaces) }
            let val = parts.first ?? rest
            var tone: MarkdownSummaryTone = .neutral
            var badge: String? = nil
            for tag in parts.dropFirst() where !tag.isEmpty {
                switch tag.lowercased() {
                case "ok", "green", "pass", "done": tone = .ok
                case "warn", "warning", "amber", "orange": tone = .warn
                case "danger", "error", "fail", "red": tone = .danger
                case "accent", "info", "blue": tone = .accent
                default:
                    if badge == nil {
                        badge = tag
                        if tone == .neutral { tone = .accent }
                    }
                }
            }
            rows.append(MarkdownSummaryRow(key: key, value: val, badge: badge, tone: tone))
        }
        return (title, rows)
    }

    static func parseCompare(_ src: String) -> [MarkdownCompareOption] {
        var out: [MarkdownCompareOption] = []
        var cur: MarkdownCompareOption? = nil
        func flush() {
            if let o = cur, !o.title.isEmpty { out.append(o) }
            cur = nil
        }
        for raw in splitLines(src) {
            let line = raw.trimmingCharacters(in: .whitespaces)
            if line.isEmpty { continue }
            if line == "---" || line == "***" { flush(); continue }
            if line.hasPrefix("#") {
                flush()
                let h = line.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces)
                let (title, rec) = stripRecommendedTag(h)
                cur = MarkdownCompareOption(title: title, recommended: rec, summary: nil, points: [])
                continue
            }
            if cur == nil {
                let (title, rec) = stripRecommendedTag(line)
                cur = MarkdownCompareOption(title: title, recommended: rec, summary: nil, points: [])
                continue
            }
            if line.hasPrefix("+ ") {
                cur?.points.append(MarkdownComparePoint(kind: .pro, text: String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)))
            } else if line.hasPrefix("- ") {
                cur?.points.append(MarkdownComparePoint(kind: .con, text: String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)))
            } else if line.hasPrefix("~ ") || line.hasPrefix("* ") || line.hasPrefix("• ") {
                cur?.points.append(MarkdownComparePoint(kind: .note, text: String(line.dropFirst(2)).trimmingCharacters(in: .whitespaces)))
            } else if cur?.summary == nil {
                cur?.summary = line
            } else {
                cur?.points.append(MarkdownComparePoint(kind: .note, text: line))
            }
        }
        flush()
        return Array(out.prefix(4))
    }

    private static func stripRecommendedTag(_ raw: String) -> (String, Bool) {
        for tag in ["[Recommended]", "[recommended]", "(Recommended)", "(recommended)", "[RECOMMENDED]"] {
            if let r = raw.range(of: tag) {
                var s = raw
                s.removeSubrange(r)
                return (s.trimmingCharacters(in: .whitespaces), true)
            }
        }
        return (raw, false)
    }

    private static func parseList(_ lines: [String], _ start: Int, _ first: ListMarker, hard: Bool,
                                  into out: inout [MarkdownBlock]) -> Int {
        var items: [MarkdownListItem] = []
        var marker = first
        var body: [String] = [first.content]
        var j = start + 1

        func finishItem() {
            while let last = body.last, isBlank(last) { body.removeLast() }
            var task: Bool?
            if let head = body.first {
                if head == "[ ]" || head.hasPrefix("[ ] ") {
                    task = false
                } else if head == "[x]" || head == "[X]" || head.hasPrefix("[x] ") || head.hasPrefix("[X] ") {
                    task = true
                }
                if task != nil {
                    body[0] = String(head.dropFirst(3).drop { $0 == " " })
                }
            }
            items.append(MarkdownListItem(task: task, blocks: parseBlocks(body, hard: hard)))
        }

        while j < lines.count {
            let line = lines[j]
            if isBlank(line) {
                body.append("")
                j += 1
                continue
            }
            let indent = leadingSpaces(line)
            if indent >= marker.contentIndent {
                body.append(stripIndent(line, marker.contentIndent))
                j += 1
                continue
            }
            if isRule(line) { break }
            if let m = listMarker(line) {
                if indent > marker.indent {
                    // A sub-list indented less than this item's content.
                    body.append(stripIndent(line, indent))
                    j += 1
                    continue
                }
                if m.ordered == first.ordered {
                    finishItem()
                    marker = m
                    body = [m.content]
                    j += 1
                    continue
                }
                break
            }
            if let last = body.last, !isBlank(last), !startsBlock(line), tableStart(lines, j) == nil {
                body.append(String(trimmedLeading(line)))   // lazy continuation
                j += 1
                continue
            }
            break
        }
        finishItem()
        out.append(.list(MarkdownList(ordered: first.ordered, start: first.number, items: items)))
        return j
    }

    private static func parseTable(_ lines: [String], _ start: Int, _ aligns: [MarkdownColumnAlignment],
                                   into out: inout [MarkdownBlock]) -> Int {
        let width = aligns.count
        func fit(_ cells: [String]) -> [String] {
            if cells.count == width { return cells }
            if cells.count > width { return Array(cells.prefix(width)) }
            return cells + Array(repeating: "", count: width - cells.count)
        }
        let header = fit(splitRow(lines[start]))
        var rows: [[String]] = []
        var j = start + 2
        while j < lines.count {
            let line = lines[j]
            if isBlank(line) || !line.contains("|") || fenceOpen(line) != nil || isQuote(line) { break }
            rows.append(fit(splitRow(line)))
            j += 1
        }
        out.append(.table(MarkdownTable(alignments: aligns, header: header, rows: rows)))
        return j
    }

    // MARK: - Streaming

    private static func closeLast(_ blocks: inout [MarkdownBlock]) {
        guard let last = blocks.popLast() else { return }
        switch last {
        case let .paragraph(s):
            blocks.append(.paragraph(closingDanglingInline(s)))
        case let .heading(level, s):
            blocks.append(.heading(level: level, text: closingDanglingInline(s)))
        case var .quote(inner):
            closeLast(&inner)
            blocks.append(.quote(inner))
        case var .list(list):
            if var item = list.items.popLast() {
                closeLast(&item.blocks)
                list.items.append(item)
            }
            blocks.append(.list(list))
        case var .table(table):
            if var row = table.rows.popLast() {
                if let cell = row.popLast() { row.append(closingDanglingInline(cell)) }
                table.rows.append(row)
            }
            blocks.append(.table(table))
        case var .callout(kind, inner):
            closeLast(&inner)
            blocks.append(.callout(kind: kind, blocks: inner))
        case var .details(summary, inner, defaultOpen):
            closeLast(&inner)
            blocks.append(.details(summary: summary, blocks: inner, defaultOpen: defaultOpen))
        case .code, .rule, .steps, .chips, .summary, .compare, .mermaid:
            blocks.append(last)
        }
    }
}
