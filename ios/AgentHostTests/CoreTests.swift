import CryptoKit
import Foundation
import XCTest
@testable import AgentHost

final class CoreTests: XCTestCase {

    // MARK: - Transcript ordering & gap buffering

    func testTranscriptDeduplicatesAndHealsGaps() {
        var t = Transcript(sessionId: "ses_1")
        let e1 = HostEvent(sessionId: "ses_1", seq: 1, type: EventKind.prompt, payload: .object(["text": .string("hi")]), ts: 1)
        let e2 = HostEvent(sessionId: "ses_1", seq: 2, type: EventKind.agentMessage, payload: .object(["text": .string("hello")]), ts: 2)
        let e3 = HostEvent(sessionId: "ses_1", seq: 3, type: EventKind.turnEnd, payload: .object(["stop_reason": .string("end_turn")]), ts: 3)

        XCTAssertEqual(t.ingest(e1), .appended)
        XCTAssertEqual(t.lastSeq, 1)
        XCTAssertEqual(t.ingest(e1), .duplicate)

        // Event 3 arrives before 2: held back as a gap.
        XCTAssertEqual(t.ingest(e3), .gap)
        XCTAssertEqual(t.lastSeq, 1)
        XCTAssertEqual(t.events.count, 1)
        XCTAssertEqual(t.ingest(e3), .duplicate)

        // Event 2 arrives: fills the gap and drains 3 in order.
        XCTAssertEqual(t.ingest(e2), .appended)
        XCTAssertEqual(t.lastSeq, 3)
        XCTAssertEqual(t.events.map(\.seq), [1, 2, 3])
        XCTAssertTrue(t.held.isEmpty)
    }

    // MARK: - Markdown block parser

    func testMarkdownParserHandlesHeadingsCodeTablesAndStreaming() {
        let src = """
        # Title

        Hello **world**

        | A | B |
        | :--- | ---: |
        | 1 | 2 |

        ```swift
        let x = 1
        ```
        """
        let doc = MarkdownParser.document(src)
        XCTAssertEqual(doc.blocks.count, 4)
        XCTAssertEqual(doc.blocks[0], .heading(level: 1, text: "Title"))
        XCTAssertEqual(doc.blocks[1], .paragraph("Hello **world**"))
        if case let .table(tbl) = doc.blocks[2] {
            XCTAssertEqual(tbl.header, ["A", "B"])
            XCTAssertEqual(tbl.alignments, [.left, .right])
            XCTAssertEqual(tbl.rows, [["1", "2"]])
        } else {
            XCTFail("expected table block")
        }
        XCTAssertEqual(doc.blocks[3], .code(language: "swift", code: "let x = 1", closed: true))

        // Unclosed fence while streaming stays marked open.
        let streaming = MarkdownParser.parse("```rust\nfn main() {", streaming: true)
        XCTAssertEqual(streaming, [.code(language: "rust", code: "fn main() {", closed: false)])
    }

    // MARK: - Live Markdown highlighter

    func testMarkdownLiveHighlightsBoldAndInlineCode() {
        let runs = MarkdownLive.runs("hi **bold** `code`")
        XCTAssertFalse(runs.isEmpty)
        XCTAssertTrue(runs.contains { $0.style.contains(.bold) })
        XCTAssertTrue(runs.contains { $0.style.contains(.code) })
        XCTAssertTrue(runs.contains { $0.style.contains(.mark) })
    }

    // MARK: - Push encryption round-trip (ChaCha20-Poly1305)

    func testPushCryptoDecryptsValidPayloadAndRejectsWrongKeyOrTamper() throws {
        let key = Data((0..<32).map { UInt8($0) })
        let content = PushContent(
            kind: "approval",
            title: "AgentOS",
            body: "Approve git push",
            sessionId: "ses_123",
            approvalId: "apr_456"
        )
        let plain = try JSONEncoder().encode(content)
        let box = try ChaChaPoly.seal(
            plain,
            using: SymmetricKey(data: key),
            authenticating: PushCrypto.associatedData
        )
        let sealed = PushCrypto.base64URLEncode(box.combined)

        let opened = try PushCrypto.decrypt(sealed, key: key)
        XCTAssertEqual(opened, content)

        // Wrong key must fail.
        let wrongKey = Data(repeating: 9, count: 32)
        XCTAssertThrowsError(try PushCrypto.decrypt(sealed, key: wrongKey))

        // Tampered ciphertext must fail.
        var tampered = box.combined
        tampered[tampered.count - 1] ^= 1
        XCTAssertThrowsError(try PushCrypto.decrypt(PushCrypto.base64URLEncode(tampered), key: key))
    }

    // MARK: - Slash commands

    func testSlashCommandsRankingAndLeadingDetection() {
        let cmds = [
            SessionCommand(name: "review", description: "Review changes", hint: nil),
            SessionCommand(name: "project:release", description: "Cut a release", hint: nil),
        ]
        let all = SlashCommands.suggestions(text: "/", sideQuestions: true, commands: cmds)
        XCTAssertEqual(all.map(\.command), ["/btw", "/review", "/project:release"])

        let partMatch = SlashCommands.suggestions(text: "/rel", sideQuestions: true, commands: cmds)
        XCTAssertEqual(partMatch.map(\.command), ["/project:release"])

        XCTAssertEqual(SlashCommands.leading(text: "/review the diff", sideQuestions: true, commands: cmds), "/review")
        XCTAssertEqual(SlashCommands.leading(text: "/btw quick question", sideQuestions: true, commands: cmds), "/btw")
        XCTAssertNil(SlashCommands.leading(text: "/unknown cmd", sideQuestions: true, commands: cmds))
    }

    // MARK: - Automation schedules & notes

    func testScheduleDraftRoundTripsPresets() {
        let weekdays = ScheduleDraft(cron: "30 9 * * 1-5")
        XCTAssertEqual(weekdays.preset, .weekdays)
        XCTAssertEqual(weekdays.hour, 9)
        XCTAssertEqual(weekdays.minute, 30)
        XCTAssertEqual(weekdays.cron, "30 9 * * 1-5")

        let hourly = ScheduleDraft(cron: "@hourly")
        XCTAssertEqual(hourly.preset, .hourly)
        XCTAssertEqual(hourly.cron, "0 * * * *")

        let custom = ScheduleDraft(cron: "*/15 * * * *")
        XCTAssertEqual(custom.preset, .custom)
        XCTAssertEqual(custom.cron, "*/15 * * * *")
    }

    func testNoteTitleBodyAndSorting() {
        XCTAssertEqual(NoteModel.title(of: "\n  First line  \nSecond line"), "First line")
        XCTAssertEqual(NoteModel.body(of: "First line\nSecond line\nThird"), "Second line\nThird")
        XCTAssertEqual(NoteModel.clean("\n\nHello   \n"), "Hello")

        let openOld = NoteModel(noteId: "n1", workspaceId: "w", text: "a", doneAt: nil, createdAt: 10, updatedAt: 10)
        let openNew = NoteModel(noteId: "n2", workspaceId: "w", text: "b", doneAt: nil, createdAt: 20, updatedAt: 20)
        let doneRecent = NoteModel(noteId: "n3", workspaceId: "w", text: "c", doneAt: 30, createdAt: 5, updatedAt: 30)
        XCTAssertEqual(NoteModel.sorted([doneRecent, openOld, openNew]).map(\.noteId), ["n2", "n1", "n3"])
    }

    // MARK: - Session fork rows

    func testBuildRowsPlacesForkPointAndForkedFromDivider() {
        let events: [HostEvent] = [
            HostEvent(sessionId: "s", seq: 1, type: EventKind.prompt, payload: .object(["text": .string("first")]), ts: 10),
            HostEvent(sessionId: "s", seq: 2, type: EventKind.agentMessage, payload: .object(["text": .string("reply 1")]), ts: 20),
            HostEvent(sessionId: "s", seq: 3, type: EventKind.sessionCursor, payload: .object([
                "cursor_id": .string("cur_1"),
                "cutoff_seq": .number(2),
                "can_fork": .bool(true),
                "has_checkpoint": .bool(true),
            ]), ts: 30),
            HostEvent(sessionId: "s", seq: 4, type: EventKind.prompt, payload: .object(["text": .string("second")]), ts: 40),
            HostEvent(sessionId: "s", seq: 5, type: EventKind.sessionState, payload: .object([
                "state": .string("created"),
                "forked_from": .object([
                    "session_id": .string("ses_parent"),
                    "title": .string("Parent Task"),
                ]),
            ]), ts: 50),
        ]
        let rows = buildRows(events)
        XCTAssertEqual(rows.count, 5)
        if case let .forkPoint(_, cid, hasCp) = rows[2] {
            XCTAssertEqual(cid, "cur_1")
            XCTAssertTrue(hasCp)
        } else {
            XCTFail("expected forkPoint inserted after reply 1, got \(rows)")
        }
        if case let .forkedFrom(_, origin) = rows[4] {
            XCTAssertEqual(origin.sessionId, "ses_parent")
            XCTAssertEqual(origin.title, "Parent Task")
        } else {
            XCTFail("expected forkedFrom divider at seq 5, got \(rows)")
        }
    }

    func testBuildRowsHidesRewoundEventsAndTracksEditablePrompts() {
        let events: [HostEvent] = [
            HostEvent(sessionId: "s", seq: 1, type: EventKind.sessionState, payload: .object(["state": .string("idle")]), ts: 10),
            HostEvent(sessionId: "s", seq: 2, type: EventKind.prompt, payload: .object(["text": .string("turn 1"), "tracked": .bool(true)]), ts: 20),
            HostEvent(sessionId: "s", seq: 3, type: EventKind.sessionState, payload: .object(["state": .string("running"), "prompt_seq": .number(2)]), ts: 25),
            HostEvent(sessionId: "s", seq: 4, type: EventKind.agentMessage, payload: .object(["text": .string("reply 1")]), ts: 30),
            HostEvent(sessionId: "s", seq: 5, type: EventKind.sessionCursor, payload: .object([
                "cursor_id": .string("cur_1"),
                "cutoff_seq": .number(4),
                "can_fork": .bool(true),
            ]), ts: 35),
            HostEvent(sessionId: "s", seq: 6, type: EventKind.prompt, payload: .object(["text": .string("turn 2 typo"), "tracked": .bool(true)]), ts: 40),
            HostEvent(sessionId: "s", seq: 7, type: EventKind.sessionState, payload: .object(["state": .string("running"), "prompt_seq": .number(6)]), ts: 45),
            HostEvent(sessionId: "s", seq: 8, type: EventKind.agentMessage, payload: .object(["text": .string("wrong reply")]), ts: 50),
            HostEvent(sessionId: "s", seq: 9, type: EventKind.sessionRewound, payload: .object([
                "cutoff_seq": .number(4),
                "replaced_prompt_seq": .number(6),
                "restored_files": .bool(true),
            ]), ts: 55),
            HostEvent(sessionId: "s", seq: 10, type: EventKind.prompt, payload: .object(["text": .string("turn 2 fixed"), "tracked": .bool(true)]), ts: 60),
            HostEvent(sessionId: "s", seq: 11, type: EventKind.sessionState, payload: .object(["state": .string("running"), "prompt_seq": .number(10)]), ts: 65),
            HostEvent(sessionId: "s", seq: 12, type: EventKind.agentMessage, payload: .object(["text": .string("good reply")]), ts: 70),
        ]
        let rows = buildRows(events)
        let promptTexts = rows.compactMap { row -> String? in
            if case let .prompt(_, text, _, _, _) = row { return text }
            return nil
        }
        XCTAssertEqual(promptTexts, ["turn 1", "turn 2 fixed"])
        let replyTexts = rows.compactMap { row -> String? in
            if case let .agentMessage(_, text) = row { return text }
            return nil
        }
        XCTAssertEqual(replyTexts, ["reply 1", "good reply"])
    }

    /// Where a session was handed to another agent (`agent.changed`,
    /// protocol 35) the transcript has a row saying who carries it on.
    func testHandoffShowsWhoCarriesTheSessionOn() {
        let events: [HostEvent] = [
            HostEvent(sessionId: "s", seq: 1, type: EventKind.prompt, payload: .object(["text": .string("turn 1"), "tracked": .bool(true)]), ts: 10),
            HostEvent(sessionId: "s", seq: 2, type: EventKind.sessionState, payload: .object(["state": .string("running"), "prompt_seq": .number(1)]), ts: 15),
            HostEvent(sessionId: "s", seq: 3, type: EventKind.agentMessage, payload: .object(["text": .string("reply 1")]), ts: 20),
            HostEvent(sessionId: "s", seq: 4, type: EventKind.agentChanged, payload: .object([
                "from": .object(["agent": .string("antigravity"), "name": .string("Antigravity CLI")]),
                "to": .object(["agent": .string("claude"), "name": .string("Claude Code")]),
                "device": .string("phone"),
            ]), ts: 25),
            HostEvent(sessionId: "s", seq: 5, type: EventKind.prompt, payload: .object(["text": .string("turn 2"), "tracked": .bool(true)]), ts: 30),
            HostEvent(sessionId: "s", seq: 6, type: EventKind.sessionState, payload: .object(["state": .string("running"), "prompt_seq": .number(5)]), ts: 35),
            HostEvent(sessionId: "s", seq: 7, type: EventKind.agentMessage, payload: .object(["text": .string("reply 2")]), ts: 40),
        ]
        let rows = buildRows(events)
        let seams = rows.compactMap { row -> (Int64, String, String?)? in
            if case let .agentChanged(seq, to, from) = row { return (seq, to, from) }
            return nil
        }
        XCTAssertEqual(seams.count, 1)
        XCTAssertEqual(seams.first?.0, 4)
        XCTAssertEqual(seams.first?.1, "Claude Code")
        XCTAssertEqual(seams.first?.2, "Antigravity CLI")
        // It sits between the old agent's reply and the next message.
        let ids = rows.map(\.eventSeq)
        XCTAssertEqual(ids, ids.sorted())
    }

    func testQuotaFormattingHelpers() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        let shortWin = QuotaWindowModel(
            id: "five_hour",
            label: "5-hour",
            windowMinutes: 300,
            usedPct: 37.5,
            resetsAt: Int64(now.timeIntervalSince1970 * 1000) + (2 * 3600 + 15 * 60) * 1000
        )
        XCTAssertTrue(shortWin.isShortTerm)
        XCTAssertEqual(shortWin.remainingPct, 62.5)
        XCTAssertTrue(resetText(for: shortWin, now: now).hasPrefix("Resets in 2 h 15 min"))

        let idleWin = QuotaWindowModel(id: "5h", label: "5-hour", windowMinutes: 300, usedPct: 0, resetsAt: nil)
        XCTAssertEqual(resetText(for: idleWin, now: now), "Starts with your next message")

        let weekWin = QuotaWindowModel(id: "seven_day", label: "Weekly", windowMinutes: 10_080, usedPct: 10,
                                       resetsAt: Int64(now.timeIntervalSince1970 * 1000) + 3 * 86_400_000)
        XCTAssertTrue(resetText(for: weekWin, now: now).hasPrefix("Resets "))
        XCTAssertTrue(resetText(for: weekWin, now: now).contains(" at "))

        XCTAssertEqual(formatCompactTokens(850), "850")
        XCTAssertEqual(formatCompactTokens(14_200), "14.2K")
        XCTAssertEqual(formatCompactTokens(250_000), "250K")
        XCTAssertEqual(formatCompactTokens(1_920_000), "1.9M")
    }

    /// Consecutive identical `session.state` failures (with intermediate
    /// `starting` / `resuming` retries between them) collapse into one row
    /// with a repeat count.
    func testConsecutiveIdenticalSessionFailuresCollapse() {
        let reason = "the session's worktree /wt/ses_1 is not usable: git rev-parse failed"
        let events: [HostEvent] = [
            HostEvent(sessionId: "s", seq: 1, type: EventKind.sessionState, payload: .object(["state": .string("failed"), "reason": .string(reason)]), ts: 10),
            HostEvent(sessionId: "s", seq: 2, type: EventKind.sessionState, payload: .object(["state": .string("starting"), "reason": .string("resuming")]), ts: 20),
            HostEvent(sessionId: "s", seq: 3, type: EventKind.sessionState, payload: .object(["state": .string("failed"), "reason": .string(reason)]), ts: 30),
            HostEvent(sessionId: "s", seq: 4, type: EventKind.sessionState, payload: .object(["state": .string("starting"), "reason": .string("resuming")]), ts: 40),
            HostEvent(sessionId: "s", seq: 5, type: EventKind.sessionState, payload: .object(["state": .string("failed"), "reason": .string(reason)]), ts: 50),
        ]
        let rows = buildRows(events)
        let failed = rows.compactMap { row -> (Int64, Int)? in
            if case let .state(seq, state, _, _, _, count) = row, state == SessionStateName.failed {
                return (seq, count)
            }
            return nil
        }
        XCTAssertEqual(failed.count, 1)
        XCTAssertEqual(failed.first?.0, 5)
        XCTAssertEqual(failed.first?.1, 3)
    }

    // MARK: - Rich Markdown blocks, Mermaid diagrams, and resolved decisions

    func testMarkdownParserParsesRichBlocksAndOrdinals() {
        let src = """
        ## Deployment Plan

        > [!TIP]
        > Pin this section before continuing.

        <details>
        <summary>Advanced flags</summary>
        Set `RUST_LOG=debug`.
        </details>

        ```steps
        title: Release Checks
        - [x] Run clippy
        - [ ] Tag release | Push signed tag
        ```

        ```summary
        title: Status
        Rust: Passing | ok | v39
        ```

        ```compare
        ### SQLite (Recommended)
        Single file store.
        + Zero setup
        - Single writer
        ```

        ```mermaid
        flowchart LR
          A[Host] --> B[iOS]
        ```

        ```chips
        - Run tests | Execute full test suite
        - Ship it
        ```
        """
        let doc = MarkdownParser.document(src)
        XCTAssertEqual(doc.sectionOrdinals[0], 0)
        XCTAssertTrue(doc.blocks.contains { if case .callout(.tip, _) = $0 { return true }; return false })
        XCTAssertTrue(doc.blocks.contains { if case .details("Advanced flags", _, false) = $0 { return true }; return false })
        XCTAssertTrue(doc.blocks.contains {
            if case let .steps(title, items, _, true) = $0 {
                return title == "Release Checks" && items.count == 2 && items[0].defaultDone && !items[1].defaultDone
            }
            return false
        })
        XCTAssertTrue(doc.blocks.contains {
            if case let .summary(title, rows, _, true) = $0 {
                return title == "Status" && rows.first?.tone == .ok && rows.first?.badge == "v39"
            }
            return false
        })
        XCTAssertTrue(doc.blocks.contains {
            if case let .compare(opts, _, true) = $0 {
                return opts.count == 1 && opts[0].recommended && opts[0].points.count == 2
            }
            return false
        })
        XCTAssertTrue(doc.blocks.contains { if case .mermaid(_, true) = $0 { return true }; return false })
        XCTAssertTrue(doc.blocks.contains {
            if case let .chips(chips, true) = $0 {
                return chips.count == 2 && chips[0].prompt == "Execute full test suite" && chips[1].prompt == "Ship it"
            }
            return false
        })
        // Five fenced blocks indexed 0..4 for cross-platform `fence:N` pin anchors.
        XCTAssertEqual(doc.fenceOrdinals.values.sorted(), [0, 1, 2, 3, 4])
    }

    func testMermaidParserHandlesCoreDiagramTypes() {
        if case let .flowchart(fc) = MermaidParser.parse("flowchart LR\n  A[Start] -->|ok| B((Done))") {
            XCTAssertEqual(fc.direction, .leftRight)
            XCTAssertEqual(fc.nodes.count, 2)
            XCTAssertEqual(fc.edges.first?.label, "ok")
        } else {
            XCTFail("expected flowchart")
        }

        if case let .sequence(seq) = MermaidParser.parse("sequenceDiagram\n  Client->>Host: message_pin.add\n  Host-->>Client: ok") {
            XCTAssertEqual(seq.participants.count, 2)
            XCTAssertEqual(seq.messages.count, 2)
            XCTAssertTrue(seq.messages[1].dashed)
        } else {
            XCTFail("expected sequence diagram")
        }

        if case let .pie(pie) = MermaidParser.parse("pie title Time\n  \"Rust\" : 60\n  \"Swift\" : 40") {
            XCTAssertEqual(pie.title, "Time")
            XCTAssertEqual(pie.slices.count, 2)
        } else {
            XCTFail("expected pie diagram")
        }
    }

    func testBuildRowsPairsResolvedDecisionEvents() {
        let events: [HostEvent] = [
            HostEvent(sessionId: "s", seq: 1, type: EventKind.decisionRequested, payload: .object([
                "decision_id": .string("dec_1"),
                "title": .string("Choose layout"),
            ]), ts: 10),
            HostEvent(sessionId: "s", seq: 2, type: EventKind.decisionResolved, payload: .object([
                "decision_id": .string("dec_1"),
                "option_labels": .array([.string("Native cards"), .string("Mermaid")]),
                "note": .string("Keep ticks local"),
            ]), ts: 20),
        ]
        let rows = buildRows(events)
        XCTAssertEqual(rows.count, 1)
        if case let .decisionResolved(seq, title, labels, _, note, deferred, _, _) = rows[0] {
            XCTAssertEqual(seq, 1)
            XCTAssertEqual(title, "Choose layout")
            XCTAssertEqual(labels, ["Native cards", "Mermaid"])
            XCTAssertEqual(note, "Keep ticks local")
            XCTAssertFalse(deferred)
        } else {
            XCTFail("expected decisionResolved row, got \(rows)")
        }
    }

    // MARK: - Diff parsing & CodeReviewSectionBuilder

    func testDiffParserHandlesModifiedBinaryRenamedQuotedAndTabs() {
        let patch = [
            "diff --git a/src/app.swift b/src/app.swift",
            "--- a/src/app.swift",
            "+++ b/src/app.swift",
            "@@ -98,3 +98,4 @@ func run() {",
            " \tlet a = 1\r",
            "-\toldCall()\r",
            "+\tnewCall(with: \"longer argument\")\r",
            "+    return a",
            "diff --git a/assets/icon.png b/assets/icon.png",
            "new file mode 100644",
            "Binary files /dev/null and b/assets/icon.png differ",
            "diff --git a/old.swift b/new.swift",
            "similarity index 100%",
            "rename from old.swift",
            "rename to new.swift",
            "diff --git \"a/dir/my file.txt\" \"b/dir/my file.txt\"",
            "--- \"a/dir/my file.txt\"",
            "+++ \"b/dir/my file.txt\"",
            "@@ -1,1 +1,1 @@",
            "-hi",
            "+hello",
        ].joined(separator: "\n")

        let files = DiffParser.parseUnifiedDiff(patch)
        XCTAssertEqual(files.count, 4)

        let app = files[0]
        XCTAssertEqual(app.path, "src/app.swift")
        XCTAssertEqual(app.added, 2)
        XCTAssertEqual(app.removed, 1)
        XCTAssertFalse(app.isBinary)
        XCTAssertEqual(app.maxLineNumberDigits, 3)
        XCTAssertEqual(app.lines.count, 5)
        XCTAssertEqual(app.lines[1].displayText, "    let a = 1")
        XCTAssertEqual(app.lines[3].displayText, "    newCall(with: \"longer argument\")")
        XCTAssertTrue(app.lines[3].isASCII)
        XCTAssertEqual(app.maxLineColumns, app.lines[3].columnCount)
        XCTAssertEqual(app.widestLineText, app.lines[3].displayText)

        let bin = files[1]
        XCTAssertEqual(bin.path, "assets/icon.png")
        XCTAssertTrue(bin.isBinary)
        XCTAssertTrue(bin.lines.isEmpty)

        let renamed = files[2]
        XCTAssertEqual(renamed.path, "new.swift")
        XCTAssertTrue(renamed.isRenamed)
        XCTAssertTrue(renamed.lines.isEmpty)

        let quoted = files[3]
        XCTAssertEqual(quoted.path, "dir/my file.txt")
        XCTAssertEqual(quoted.added, 1)
        XCTAssertEqual(quoted.removed, 1)

        // File line splitting must also handle CRLF lines (including blank CRLF lines) and tabs.
        let crlfFile = DiffParser.parseFileLines("first\r\n\r\n\tthird\r\nfourth")
        XCTAssertEqual(crlfFile.rawLines, ["first", "", "\tthird", "fourth"])
        XCTAssertEqual(crlfFile.displayLines, ["first", "", "    third", "fourth"])
    }

    func testDiffParserDefaultCollapsedPaths() {
        let small = ParsedDiffFile(path: "src/main.rs", added: 3, removed: 1, lines: [])
        let lock = ParsedDiffFile(path: "Cargo.lock", added: 20, removed: 5, lines: [])
        let hugeLines = (0..<(DiffParser.autoCollapseLineThreshold + 5)).map { i in
            ParsedDiffLine(id: i, kind: .added, oldLine: nil, newLine: i + 1, text: "line \(i)")
        }
        let huge = ParsedDiffFile(path: "generated/schema.json", added: hugeLines.count, removed: 0, lines: hugeLines)

        // Single huge file stays open.
        XCTAssertTrue(DiffParser.defaultCollapsedPaths(for: [huge]).isEmpty)

        // Multi-file diff collapses lockfiles and huge diffs, keeping normal files open.
        let collapsed = DiffParser.defaultCollapsedPaths(for: [small, lock, huge])
        XCTAssertEqual(collapsed, Set(["Cargo.lock", "generated/schema.json"]))

        // Commented files stay open even if they match auto-collapse rules.
        let withComment = DiffParser.defaultCollapsedPaths(
            for: [small, lock, huge],
            commentedPaths: Set(["Cargo.lock"])
        )
        XCTAssertEqual(withComment, Set(["generated/schema.json"]))

        // Never collapse every single file; keep the first one open.
        let allHuge = DiffParser.defaultCollapsedPaths(for: [lock, huge])
        XCTAssertEqual(allHuge, Set(["generated/schema.json"]))
    }

    func testCodeReviewSectionBuilderAnchorsCommentsWithoutDuplicating() {
        let patch = """
        diff --git a/foo.swift b/foo.swift
        --- a/foo.swift
        +++ b/foo.swift
        @@ -41,2 +41,2 @@
         context
        -let x = 1
        +let x = 2
        diff --git a/pic.png b/pic.png
        Binary files /dev/null and b/pic.png differ
        """
        let changes = SessionChangesData(
            branch: "feat/smooth",
            against: "origin/main",
            files: DiffParser.parseUnifiedDiff(patch),
            truncated: false
        )
        let filePin = ReviewPinModel(
            pinId: "p_file", sessionId: "s", path: "foo.swift",
            startLine: 0, endLine: 0, snippet: nil, note: "File note",
            status: .queued, appliedSeq: nil, createdAt: 1, updatedAt: 1
        )
        let linePin = ReviewPinModel(
            pinId: "p_42", sessionId: "s", path: "foo.swift",
            startLine: 42, endLine: 42, snippet: "let x = 2", note: "Check value",
            status: .queued, appliedSeq: nil, createdAt: 2, updatedAt: 2
        )
        let appliedPin = ReviewPinModel(
            pinId: "p_done", sessionId: "s", path: "foo.swift",
            startLine: 42, endLine: 42, snippet: nil, note: "Already sent",
            status: .applied, appliedSeq: 9, createdAt: 3, updatedAt: 3
        )

        let sections = CodeReviewSectionBuilder.build(
            document: .diff(changes),
            collapsedFiles: [],
            activePins: [filePin, linePin, appliedPin]
        )
        XCTAssertEqual(sections.count, 2)

        let foo = sections[0]
        XCTAssertEqual(foo.commentCount, 2)
        // Rows: [filePin, hunk, context(41), removed(42), added(42), linePin]
        XCTAssertEqual(foo.rows.count, 6)
        XCTAssertEqual(foo.rows[0], .comment(filePin))
        if case let .line(removedItem) = foo.rows[3] {
            XCTAssertEqual(removedItem.kind, .removed)
            XCTAssertFalse(removedItem.hasComments)
        } else {
            XCTFail("expected removed line at row 3")
        }
        if case let .line(addedItem) = foo.rows[4] {
            XCTAssertEqual(addedItem.kind, .added)
            XCTAssertTrue(addedItem.hasComments)
        } else {
            XCTFail("expected added line at row 4")
        }
        XCTAssertEqual(foo.rows[5], .comment(linePin))

        // Binary section produces a single notice row.
        XCTAssertEqual(sections[1].rows, [.notice("Binary file changed")])

        // Collapsed section has empty rows while preserving comment count.
        let collapsed = CodeReviewSectionBuilder.build(
            document: .diff(changes),
            collapsedFiles: Set(["foo.swift"]),
            activePins: [filePin, linePin]
        )
        XCTAssertTrue(collapsed[0].isCollapsed)
        XCTAssertTrue(collapsed[0].rows.isEmpty)
        XCTAssertEqual(collapsed[0].commentCount, 2)

        // Single-file section hides header and emits truncation notice.
        let fileContent = SessionFileContent(
            path: "foo.swift",
            size: 2_000_000,
            lines: ["line 1", "\tline 2"],
            binary: false,
            truncated: true
        )
        let fileSections = CodeReviewSectionBuilder.build(
            document: .file(fileContent),
            collapsedFiles: [],
            activePins: [linePin]
        )
        XCTAssertEqual(fileSections.count, 1)
        XCTAssertFalse(fileSections[0].showsHeader)
        XCTAssertEqual(fileSections[0].rows.first, .notice("Large file — showing first 1 MB."))
    }
}
