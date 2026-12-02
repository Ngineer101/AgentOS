import Foundation

// Markdown styled as you type it in the message box: `**bold**` is bold,
// `code` between backticks is monospaced, a `> quote` and a `# heading` look
// like one, and the marks themselves stay, dimmed. Nothing is hidden or
// moved: the text is exactly what was typed and what is sent.
//
// A scanner of its own, not `MarkdownParser`: it has to give a style for
// every character of half-written Markdown. The same rules as the desktop's
// `desktop/src/mdlive.rs`; keep the two in step. It works on UTF-16 units,
// so its ranges are `NSRange`s of the text view's storage. Pure Foundation.

/// How a run of the text is drawn: any of these.
struct MarkdownLiveStyle: OptionSet, Hashable {
    let rawValue: UInt8

    static let bold = MarkdownLiveStyle(rawValue: 1)
    static let italic = MarkdownLiveStyle(rawValue: 1 << 1)
    /// Between backticks.
    static let code = MarkdownLiveStyle(rawValue: 1 << 2)
    /// Markdown's own characters (`**`, a backtick, `#`, `>`, `-`, a link's
    /// address): dimmed.
    static let mark = MarkdownLiveStyle(rawValue: 1 << 3)
    static let quote = MarkdownLiveStyle(rawValue: 1 << 4)
    /// A link's words.
    static let link = MarkdownLiveStyle(rawValue: 1 << 5)
    static let strike = MarkdownLiveStyle(rawValue: 1 << 6)
    /// A line inside a code fence.
    static let block = MarkdownLiveStyle(rawValue: 1 << 7)
}

enum MarkdownLive {
    private typealias U = UInt16

    private static let space: U = 0x20, tab: U = 0x09, newline: U = 0x0A, carriage: U = 0x0D
    private static let tick: U = 0x60, tilde: U = 0x7E, star: U = 0x2A, underscore: U = 0x5F
    private static let backslash: U = 0x5C, hash: U = 0x23, greater: U = 0x3E
    private static let minus: U = 0x2D, plus: U = 0x2B, dot: U = 0x2E
    private static let open: U = 0x5B, close: U = 0x5D, openParen: U = 0x28, closeParen: U = 0x29
    private static let lowerX: U = 0x78, upperX: U = 0x58

    private static func isSpace(_ c: U) -> Bool { c == space || c == tab }
    private static func isDigit(_ c: U) -> Bool { c >= 0x30 && c <= 0x39 }
    /// A letter or digit, or anything outside ASCII.
    private static func isWord(_ c: U) -> Bool {
        isDigit(c) || (c >= 0x41 && c <= 0x5A) || (c >= 0x61 && c <= 0x7A) || c >= 0x80
    }
    private static func isPunctuation(_ c: U) -> Bool {
        (c >= 0x21 && c <= 0x2F) || (c >= 0x3A && c <= 0x40) || (c >= 0x5B && c <= 0x60) || (c >= 0x7B && c <= 0x7E)
    }

    /// How many `c`s in a row start at `at` (before `to`).
    private static func run(_ b: [U], _ at: Int, _ to: Int, _ c: U) -> Int {
        var n = 0
        while at + n < to, b[at + n] == c { n += 1 }
        return n
    }

    /// Where a run of exactly `n` backticks starts in `from..<to`.
    private static func closingTicks(_ b: [U], _ from: Int, _ to: Int, _ n: Int) -> Int? {
        var i = from
        while i < to {
            if b[i] == tick {
                let m = run(b, i, to, tick)
                if m == n { return i }
                i += m
            } else {
                i += 1
            }
        }
        return nil
    }

    /// Where the run of `n` `c`s that closes emphasis opened before `from`
    /// starts: not inside code, not escaped, right after a character that
    /// isn't a space, and for `_` not inside a word.
    private static func closingEmphasis(_ b: [U], _ from: Int, _ to: Int, _ c: U, _ n: Int) -> Int? {
        var i = from
        while i < to {
            if b[i] == backslash {
                i += 2
            } else if b[i] == tick {
                let m = run(b, i, to, tick)
                if let j = closingTicks(b, i + m, to, m) { i = j + m } else { i += m }
            } else if b[i] == c {
                let m = run(b, i, to, c)
                if m == n, i > from, !isSpace(b[i - 1]), c != underscore || i + m == to || !isWord(b[i + m]) {
                    return i
                }
                i += m
            } else {
                i += 1
            }
        }
        return nil
    }

    private static func add(_ f: inout [UInt8], _ from: Int, _ to: Int, _ style: MarkdownLiveStyle) {
        var i = from
        while i < to {
            f[i] |= style.rawValue
            i += 1
        }
    }

    /// Emphasis, code and links in `from..<to` of one line, all of it drawn
    /// with `base` too.
    private static func inline(_ b: [U], _ from: Int, _ to: Int, _ base: MarkdownLiveStyle, _ f: inout [UInt8]) {
        add(&f, from, to, base)
        var i = from
        while i < to {
            let c = b[i]
            if c == backslash, i + 1 < to, isPunctuation(b[i + 1]) {
                add(&f, i, i + 1, .mark)
                i += 2
            } else if c == tick {
                let n = run(b, i, to, tick)
                if let j = closingTicks(b, i + n, to, n) {
                    add(&f, i, i + n, .mark)
                    add(&f, i + n, j, .code)
                    add(&f, j, j + n, .mark)
                    i = j + n
                } else {
                    i += n
                }
            } else if c == star || c == underscore || c == tilde {
                let n = run(b, i, to, c)
                let count = c == tilde ? n == 2 : n <= 3
                let opens = count && i + n < to && !isSpace(b[i + n]) && (c != underscore || i == 0 || !isWord(b[i - 1]))
                if opens, let j = closingEmphasis(b, i + n, to, c, n) {
                    var style: MarkdownLiveStyle = [.bold, .italic]
                    if c == tilde {
                        style = .strike
                    } else if n == 1 {
                        style = .italic
                    } else if n == 2 {
                        style = .bold
                    }
                    add(&f, i, i + n, .mark)
                    inline(b, i + n, j, style, &f)
                    add(&f, j, j + n, .mark)
                    i = j + n
                } else {
                    i += n
                }
            } else if c == open {
                // `[words](address)`: the words are the link, the rest is marks.
                var end: (Int, Int)?
                var j = i + 1
                while j < to, !(b[j] == close && b[j - 1] != backslash) { j += 1 }
                if j + 1 < to, b[j + 1] == openParen {
                    var k = j + 2
                    while k < to, b[k] != closeParen { k += 1 }
                    if k < to { end = (j, k) }
                }
                if let found = end, found.0 > i + 1 {
                    add(&f, i, i + 1, .mark)
                    inline(b, i + 1, found.0, .link, &f)
                    add(&f, found.0, found.1 + 1, .mark)
                    i = found.1 + 1
                } else {
                    i += 1
                }
            } else {
                i += 1
            }
        }
    }

    /// One line, `start..<end` without its line ending. `fence`: the code
    /// fence it is inside.
    private static func line(_ b: [U], _ start: Int, _ end: Int, _ fence: inout (U, Int)?, _ f: inout [UInt8]) {
        var i = start
        while i < end, isSpace(b[i]) { i += 1 }
        let ticks = i < end && (b[i] == tick || b[i] == tilde) ? run(b, i, end, b[i]) : 0
        if let inside = fence {
            // Its closing fence: the same character, at least as many, and
            // nothing else.
            var closes = ticks >= inside.1 && b[i] == inside.0
            if closes {
                var k = i + ticks
                while k < end {
                    if !isSpace(b[k]) { closes = false }
                    k += 1
                }
            }
            if closes {
                fence = nil
                add(&f, start, end, .mark)
            } else {
                add(&f, start, end, .block)
            }
            return
        }
        if ticks >= 3 {
            fence = (b[i], ticks)
            add(&f, start, end, .mark)
            return
        }
        var base: MarkdownLiveStyle = []
        while i < end, b[i] == greater {
            add(&f, i, i + 1, .mark)
            base.insert(.quote)
            i += 1
            while i < end, isSpace(b[i]) { i += 1 }
        }
        let hashes = run(b, i, end, hash)
        var digits = 0
        while i + digits < end, isDigit(b[i + digits]) { digits += 1 }
        func thenSpace(_ at: Int) -> Bool { at < end && isSpace(b[at]) }
        if hashes >= 1, hashes <= 6, i + hashes == end || thenSpace(i + hashes) {
            add(&f, i, i + hashes, .mark)
            base.insert(.bold)
            i += hashes
        } else {
            // A list item's marker, and a task's box after it.
            var marker = 0
            if i < end, b[i] == minus || b[i] == star || b[i] == plus, thenSpace(i + 1) {
                marker = 1
            } else if digits >= 1, digits <= 9, i + digits < end,
                      b[i + digits] == dot || b[i + digits] == closeParen, thenSpace(i + digits + 1) {
                marker = digits + 1
            }
            if marker > 0 {
                add(&f, i, i + marker, .mark)
                i += marker + 1
                if i + 3 <= end, b[i] == open, b[i + 1] == space || b[i + 1] == lowerX || b[i + 1] == upperX,
                   b[i + 2] == close, i + 3 == end || isSpace(b[i + 3]) {
                    add(&f, i, i + 3, .mark)
                    i += 3
                }
            }
        }
        inline(b, min(i, end), end, base, &f)
    }

    /// The styled runs of `text`, in order, without the plain ones.
    static func runs(_ text: String) -> [(range: NSRange, style: MarkdownLiveStyle)] {
        let b = Array(text.utf16)
        var f = [UInt8](repeating: 0, count: b.count)
        var fence: (U, Int)?
        var at = 0
        while at < b.count {
            var next = at
            while next < b.count, b[next] != newline { next += 1 }
            var end = next
            if end > at, b[end - 1] == carriage { end -= 1 }
            line(b, at, end, &fence, &f)
            at = next + 1
        }
        var out: [(range: NSRange, style: MarkdownLiveStyle)] = []
        var i = 0
        while i < f.count {
            var j = i
            while j < f.count, f[j] == f[i] { j += 1 }
            if f[i] != 0 {
                out.append((NSRange(location: i, length: j - i), MarkdownLiveStyle(rawValue: f[i])))
            }
            i = j
        }
        return out
    }
}
