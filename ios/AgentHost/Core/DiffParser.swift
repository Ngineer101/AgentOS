import Foundation

// MARK: - Parsed git diff & file models for in-session Changes / PR Review

struct ParsedDiffLine: Identifiable, Hashable, Sendable {
    enum Kind: Hashable, Sendable {
        case hunk
        case context
        case added
        case removed
    }

    let id: Int
    let kind: Kind
    let oldLine: Int?
    let newLine: Int?
    /// Raw line text (without the leading `+`/`-`/` ` diff marker).
    let text: String
    /// Tab-expanded, `\r`-stripped text ready for monospace layout and rendering.
    let displayText: String
    /// True when every byte of `displayText` is 7-bit ASCII (constant monospace advance).
    let isASCII: Bool
    /// Monospace column count of `displayText`.
    let columnCount: Int
    /// Preformatted gutter label (`"42"` or `""`) to avoid per-frame string interpolation.
    let lineNumberText: String

    /// The line number to anchor a review comment to (prefers the new-file line number).
    var commentLine: UInt32 {
        UInt32(max(0, newLine ?? oldLine ?? 0))
    }

    init(
        id: Int,
        kind: Kind,
        oldLine: Int?,
        newLine: Int?,
        text: String,
        displayText: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.oldLine = oldLine
        self.newLine = newLine
        self.text = text
        let resolvedDisplay = displayText ?? DiffParser.expandTabs(text)
        self.displayText = resolvedDisplay
        let ascii = resolvedDisplay.utf8.allSatisfy { $0 < 0x80 }
        self.isASCII = ascii
        self.columnCount = ascii ? resolvedDisplay.utf8.count : resolvedDisplay.count
        if kind == .hunk {
            self.lineNumberText = ""
        } else {
            let num = max(0, newLine ?? oldLine ?? 0)
            self.lineNumberText = num > 0 ? String(num) : ""
        }
    }
}

struct ParsedDiffFile: Identifiable, Hashable, Sendable {
    let path: String
    let added: Int
    let removed: Int
    let lines: [ParsedDiffLine]
    let isBinary: Bool
    let isRenamed: Bool
    let maxLineColumns: Int
    let widestLineText: String
    let maxLineNumberDigits: Int

    var id: String { path }
    var fileName: String { (path as NSString).lastPathComponent }
    var directory: String {
        let dir = (path as NSString).deletingLastPathComponent
        return dir.isEmpty || dir == "." ? "" : dir
    }

    init(
        path: String,
        added: Int,
        removed: Int,
        lines: [ParsedDiffLine],
        isBinary: Bool = false,
        isRenamed: Bool = false,
        maxLineColumns: Int? = nil,
        widestLineText: String? = nil,
        maxLineNumberDigits: Int? = nil
    ) {
        self.path = path
        self.added = added
        self.removed = removed
        self.lines = lines
        self.isBinary = isBinary
        self.isRenamed = isRenamed

        if let maxLineColumns, let widestLineText, let maxLineNumberDigits {
            self.maxLineColumns = maxLineColumns
            self.widestLineText = widestLineText
            self.maxLineNumberDigits = maxLineNumberDigits
        } else {
            var maxCols = 0
            var widest = ""
            var maxLineNo: UInt32 = 0
            for line in lines where line.kind != .hunk {
                if line.columnCount > maxCols {
                    maxCols = line.columnCount
                    widest = line.displayText
                }
                let n = line.commentLine
                if n > maxLineNo { maxLineNo = n }
            }
            self.maxLineColumns = maxCols
            self.widestLineText = widest
            self.maxLineNumberDigits = DiffParser.digitCount(Int(maxLineNo))
        }
    }
}

struct SessionChangesData: Hashable, Sendable {
    let branch: String
    let against: String?
    let files: [ParsedDiffFile]
    let truncated: Bool
}

struct SessionFileContent: Hashable, Sendable {
    let path: String
    let size: UInt64
    let lines: [String]
    let displayLines: [String]
    let lineIsASCII: [Bool]
    let lineColumnCounts: [Int]
    let maxLineColumns: Int
    let widestLineText: String
    let binary: Bool
    let truncated: Bool

    var maxLineNumberDigits: Int {
        DiffParser.digitCount(lines.count)
    }

    init(
        path: String,
        size: UInt64,
        lines: [String],
        displayLines: [String],
        lineIsASCII: [Bool],
        lineColumnCounts: [Int],
        maxLineColumns: Int,
        widestLineText: String,
        binary: Bool,
        truncated: Bool
    ) {
        self.path = path
        self.size = size
        self.lines = lines
        self.displayLines = displayLines
        self.lineIsASCII = lineIsASCII
        self.lineColumnCounts = lineColumnCounts
        self.maxLineColumns = maxLineColumns
        self.widestLineText = widestLineText
        self.binary = binary
        self.truncated = truncated
    }

    init(
        path: String,
        size: UInt64,
        lines: [String],
        binary: Bool,
        truncated: Bool
    ) {
        let parsed = DiffParser.prepareFileLines(lines)
        self.init(
            path: path,
            size: size,
            lines: parsed.rawLines,
            displayLines: parsed.displayLines,
            lineIsASCII: parsed.lineIsASCII,
            lineColumnCounts: parsed.lineColumnCounts,
            maxLineColumns: parsed.maxLineColumns,
            widestLineText: parsed.widestLineText,
            binary: binary,
            truncated: truncated
        )
    }
}

/// Pure, non-isolated diff & file text parser intended to run off the main actor.
enum DiffParser {
    /// Threshold above which a file in a multi-file diff starts collapsed so
    /// huge generated/lock diffs don't bury smaller code edits.
    static let autoCollapseLineThreshold = 400

    private static let autoCollapseNames: Set<String> = [
        "Cargo.lock",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "Podfile.lock",
        "Package.resolved",
        "Gemfile.lock",
        "poetry.lock",
        "uv.lock",
        "composer.lock",
    ]

    struct PreparedFileLines: Sendable {
        let rawLines: [String]
        let displayLines: [String]
        let lineIsASCII: [Bool]
        let lineColumnCounts: [Int]
        let maxLineColumns: Int
        let widestLineText: String
    }

    /// Files that should start collapsed when opening a multi-file diff.
    /// Single-file diffs and files that already have review comments stay open.
    static func defaultCollapsedPaths(
        for files: [ParsedDiffFile],
        commentedPaths: Set<String> = []
    ) -> Set<String> {
        guard files.count > 1 else { return [] }
        var collapsed: Set<String> = []
        for file in files {
            guard !commentedPaths.contains(file.path) else { continue }
            if file.lines.count > autoCollapseLineThreshold || autoCollapseNames.contains(file.fileName) {
                collapsed.insert(file.path)
            }
        }
        // Never collapse every single file in a diff; keep the first one open.
        if collapsed.count == files.count, let first = files.first {
            collapsed.remove(first.path)
        }
        return collapsed
    }

    /// Parse standard unified git diff output into per-file line arrays with
    /// precomputed display text, ASCII flags, line-number widths, and widest lines.
    static func parseUnifiedDiff(_ patch: String) -> [ParsedDiffFile] {
        var files: [ParsedDiffFile] = []
        var currentPath: String?
        var added = 0
        var removed = 0
        var isBinary = false
        var isRenamed = false
        var lines: [ParsedDiffLine] = []
        var nextId = 0
        var oldLine = 0
        var newLine = 0
        var inHunk = false
        var maxCols = 0
        var widestText = ""
        var maxLineNo = 0

        func flush() {
            guard let path = currentPath, !path.isEmpty else { return }
            files.append(
                ParsedDiffFile(
                    path: path,
                    added: added,
                    removed: removed,
                    lines: lines,
                    isBinary: isBinary,
                    isRenamed: isRenamed,
                    maxLineColumns: maxCols,
                    widestLineText: widestText,
                    maxLineNumberDigits: digitCount(maxLineNo)
                )
            )
            currentPath = nil
            added = 0
            removed = 0
            isBinary = false
            isRenamed = false
            lines = []
            inHunk = false
            maxCols = 0
            widestText = ""
            maxLineNo = 0
        }

        func appendCodeLine(kind: ParsedDiffLine.Kind, old: Int?, new: Int?, raw: Substring) {
            let text = String(raw)
            let display = expandTabs(text)
            let parsed = ParsedDiffLine(
                id: nextId,
                kind: kind,
                oldLine: old,
                newLine: new,
                text: text,
                displayText: display
            )
            nextId += 1
            if parsed.columnCount > maxCols {
                maxCols = parsed.columnCount
                widestText = parsed.displayText
            }
            let n = Int(parsed.commentLine)
            if n > maxLineNo { maxLineNo = n }
            lines.append(parsed)
        }

        forEachLine(in: patch) { slice in
            if slice.hasPrefix("diff --git ") {
                flush()
                currentPath = extractPathFromDiffHeader(slice)
            } else if slice.hasPrefix("+++ ") {
                if let p = extractPathFromPlusPlus(slice) {
                    currentPath = p
                }
            } else if slice.hasPrefix("rename to ") {
                isRenamed = true
                currentPath = unquoteGitPath(slice.dropFirst(10))
            } else if slice.hasPrefix("Binary files ") || slice == "GIT binary patch" {
                isBinary = true
            } else if slice.hasPrefix("--- ")
                || slice.hasPrefix("index ")
                || slice.hasPrefix("new file ")
                || slice.hasPrefix("deleted file ")
                || slice.hasPrefix("similarity ")
                || slice.hasPrefix("rename from ")
                || slice.hasPrefix("old mode ")
                || slice.hasPrefix("new mode ")
            {
                return
            } else if slice.hasPrefix("@@ ") {
                inHunk = true
                let (o, n) = parseHunkHeader(slice)
                oldLine = o
                newLine = n
                let text = String(slice)
                lines.append(
                    ParsedDiffLine(
                        id: nextId,
                        kind: .hunk,
                        oldLine: nil,
                        newLine: nil,
                        text: text,
                        displayText: text
                    )
                )
                nextId += 1
            } else if inHunk {
                if slice.hasPrefix("+") {
                    added += 1
                    appendCodeLine(kind: .added, old: nil, new: newLine, raw: slice.dropFirst())
                    newLine += 1
                } else if slice.hasPrefix("-") {
                    removed += 1
                    appendCodeLine(kind: .removed, old: oldLine, new: nil, raw: slice.dropFirst())
                    oldLine += 1
                } else if slice.hasPrefix(" ") {
                    appendCodeLine(kind: .context, old: oldLine, new: newLine, raw: slice.dropFirst())
                    oldLine += 1
                    newLine += 1
                } else if slice.hasPrefix("\\") {
                    return
                }
            }
        }
        flush()
        return files
    }

    /// Split a file's text into lines and precompute display metrics off the main thread.
    static func parseFileLines(_ text: String) -> PreparedFileLines {
        var rawLines: [String] = []
        forEachLine(in: text) { slice in
            rawLines.append(String(slice))
        }
        return prepareFileLines(rawLines)
    }

    /// Iterates lines delimited by UTF-8 `\n` (`0x0A`), trimming a trailing `\r` (`0x0D`).
    /// Slicing on UTF-8 bytes avoids Swift's `Character("\r\n")` grapheme cluster trap
    /// (where `String.split(separator: "\n")` does not split CRLF lines) and avoids
    /// grapheme segmentation overhead on large diffs.
    private static func forEachLine(in text: String, _ body: (Substring) -> Void) {
        let utf8 = text.utf8
        var lineStart = utf8.startIndex
        var idx = lineStart
        let end = utf8.endIndex
        while idx < end {
            if utf8[idx] == 0x0A {
                var lineEnd = idx
                if lineEnd > lineStart {
                    let prev = utf8.index(before: lineEnd)
                    if utf8[prev] == 0x0D {
                        lineEnd = prev
                    }
                }
                body(text[lineStart..<lineEnd])
                idx = utf8.index(after: idx)
                lineStart = idx
            } else {
                idx = utf8.index(after: idx)
            }
        }
        var lineEnd = end
        if lineEnd > lineStart {
            let prev = utf8.index(before: lineEnd)
            if utf8[prev] == 0x0D {
                lineEnd = prev
            }
        }
        body(text[lineStart..<lineEnd])
    }

    static func prepareFileLines(_ rawLines: [String]) -> PreparedFileLines {
        var displayLines: [String] = []
        var lineIsASCII: [Bool] = []
        var lineColumnCounts: [Int] = []
        displayLines.reserveCapacity(rawLines.count)
        lineIsASCII.reserveCapacity(rawLines.count)
        lineColumnCounts.reserveCapacity(rawLines.count)

        var maxCols = 0
        var widest = ""

        for raw in rawLines {
            let display = expandTabs(raw)
            let ascii = display.utf8.allSatisfy { $0 < 0x80 }
            let cols = ascii ? display.utf8.count : display.count
            displayLines.append(display)
            lineIsASCII.append(ascii)
            lineColumnCounts.append(cols)
            if cols > maxCols {
                maxCols = cols
                widest = display
            }
        }

        return PreparedFileLines(
            rawLines: rawLines,
            displayLines: displayLines,
            lineIsASCII: lineIsASCII,
            lineColumnCounts: lineColumnCounts,
            maxLineColumns: maxCols,
            widestLineText: widest
        )
    }

    /// Expand `\t` to 4-column tab stops. Returns `text` directly with zero
    /// allocations when there are no tabs.
    static func expandTabs(_ text: String, tabWidth: Int = 4) -> String {
        guard text.utf8.contains(9) else { return text }
        var out = ""
        out.reserveCapacity(text.utf8.count + 16)
        var col = 0
        for ch in text {
            if ch == "\t" {
                let spaces = tabWidth - (col % tabWidth)
                for _ in 0..<spaces {
                    out.append(" ")
                }
                col += spaces
            } else {
                out.append(ch)
                col += 1
            }
        }
        return out
    }

    static func digitCount(_ value: Int) -> Int {
        if value < 10 { return 1 }
        if value < 100 { return 2 }
        if value < 1_000 { return 3 }
        if value < 10_000 { return 4 }
        if value < 100_000 { return 5 }
        return String(value).count
    }

    // MARK: - Private helpers

    private static func parseHunkHeader(_ line: Substring) -> (Int, Int) {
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

    private static func extractPathFromDiffHeader(_ line: Substring) -> String? {
        if let range = line.range(of: " \"b/") {
            let quoted = line[line.index(after: range.lowerBound)...]
            let unquoted = unquoteGitPath(quoted)
            if unquoted.hasPrefix("b/") {
                return String(unquoted.dropFirst(2))
            }
            return unquoted
        }
        if let range = line.range(of: " b/") {
            return unquoteGitPath(line[range.upperBound...])
        }
        return nil
    }

    private static func extractPathFromPlusPlus(_ line: Substring) -> String? {
        let rest = line.dropFirst(4)
        if rest == "/dev/null" { return nil }
        if rest.hasPrefix("b/") {
            return String(rest.dropFirst(2))
        }
        if rest.hasPrefix("\"b/") {
            let unquoted = unquoteGitPath(rest)
            if unquoted.hasPrefix("b/") {
                return String(unquoted.dropFirst(2))
            }
            return unquoted
        }
        return nil
    }

    private static func unquoteGitPath(_ raw: Substring) -> String {
        guard raw.first == "\"", raw.last == "\"", raw.count >= 2 else {
            return String(raw)
        }
        let inner = raw.dropFirst().dropLast()
        var result = ""
        result.reserveCapacity(inner.count)
        var idx = inner.startIndex
        while idx < inner.endIndex {
            let ch = inner[idx]
            if ch == "\\" {
                let next = inner.index(after: idx)
                if next < inner.endIndex {
                    let esc = inner[next]
                    switch esc {
                    case "\"": result.append("\"")
                    case "\\": result.append("\\")
                    case "n": result.append("\n")
                    case "t": result.append("\t")
                    default: result.append(esc)
                    }
                    idx = inner.index(after: next)
                    continue
                }
            }
            result.append(ch)
            idx = inner.index(after: idx)
        }
        return result
    }
}
