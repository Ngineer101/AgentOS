import SwiftUI
import UIKit

// MARK: - View Model & Flat Section/Row Representation

enum CodeReviewDocument {
    case diff(SessionChangesData)
    case file(SessionFileContent)
}

struct DiffJumpRequest: Equatable {
    let token: Int
    let sectionPath: String
}

struct CodeLineItem: Equatable {
    enum Kind: UInt8, Equatable {
        case context
        case added
        case removed
        case plain
    }

    let id: Int
    let kind: Kind
    let lineNumber: UInt32
    let lineNumberText: String
    let rawText: String
    let displayText: String
    let isASCII: Bool
    let columnCount: Int
    let hasComments: Bool
}

enum CodeReviewRow: Equatable {
    case hunk(text: String)
    case line(CodeLineItem)
    case comment(ReviewPinModel)
    case notice(String)
}

struct CodeReviewSection: Equatable {
    let path: String
    let fileName: String
    let directory: String
    let added: Int
    let removed: Int
    let totalLineCount: Int
    let commentCount: Int
    let isCollapsed: Bool
    let showsHeader: Bool
    let maxLineColumns: Int
    let widestLineText: String
    let lineNumberDigits: Int
    let rows: [CodeReviewRow]
}

/// Flattens a parsed diff or file + active review comments into table sections
/// in O(lines + pins) with O(1) per-line comment lookup.
enum CodeReviewSectionBuilder {
    private struct FilePinBucket {
        var fileLevel: [ReviewPinModel] = []
        var byLine: [UInt32: [ReviewPinModel]] = [:]
        var total = 0
    }

    static func build(
        document: CodeReviewDocument,
        collapsedFiles: Set<String>,
        activePins: [ReviewPinModel]
    ) -> [CodeReviewSection] {
        var pinsByPath: [String: FilePinBucket] = [:]
        for pin in activePins where pin.status != .applied {
            var bucket = pinsByPath[pin.path] ?? FilePinBucket()
            if pin.startLine == 0 {
                bucket.fileLevel.append(pin)
            } else {
                bucket.byLine[pin.startLine, default: []].append(pin)
            }
            bucket.total += 1
            pinsByPath[pin.path] = bucket
        }

        switch document {
        case let .diff(data):
            return data.files.map { file in
                buildDiffSection(
                    file: file,
                    collapsed: collapsedFiles.contains(file.path),
                    bucket: pinsByPath[file.path]
                )
            }
        case let .file(file):
            return [buildFileSection(file: file, bucket: pinsByPath[file.path])]
        }
    }

    private static func buildDiffSection(
        file: ParsedDiffFile,
        collapsed: Bool,
        bucket: FilePinBucket?
    ) -> CodeReviewSection {
        let commentCount = bucket?.total ?? 0
        if collapsed {
            return CodeReviewSection(
                path: file.path,
                fileName: file.fileName,
                directory: file.directory,
                added: file.added,
                removed: file.removed,
                totalLineCount: file.lines.count,
                commentCount: commentCount,
                isCollapsed: true,
                showsHeader: true,
                maxLineColumns: file.maxLineColumns,
                widestLineText: file.widestLineText,
                lineNumberDigits: file.maxLineNumberDigits,
                rows: []
            )
        }

        var rows: [CodeReviewRow] = []
        rows.reserveCapacity(file.lines.count + commentCount + 1)

        if let filePins = bucket?.fileLevel {
            for pin in filePins {
                rows.append(.comment(pin))
            }
        }

        if file.lines.isEmpty {
            let message: String
            if file.isBinary {
                message = "Binary file changed"
            } else if file.isRenamed {
                message = "File renamed (no content changes)"
            } else {
                message = "No text changes"
            }
            rows.append(.notice(message))
        } else {
            let lineComments = bucket?.byLine ?? [:]
            // If both a `-` line and a `+` line share the same commentLine number,
            // anchor line-N comments once on the new-file line rather than duplicating.
            var newLinesPresent: Set<UInt32> = []
            if !lineComments.isEmpty {
                for line in file.lines {
                    if let newNo = line.newLine, newNo > 0 {
                        newLinesPresent.insert(UInt32(newNo))
                    }
                }
            }
            var emittedCommentLines: Set<UInt32> = []

            for line in file.lines {
                if line.kind == .hunk {
                    rows.append(.hunk(text: line.text))
                    continue
                }
                let lineNo = line.commentLine
                var anchored: [ReviewPinModel] = []
                if lineNo > 0, let candidates = lineComments[lineNo], !candidates.isEmpty,
                   !emittedCommentLines.contains(lineNo)
                {
                    let deferToNewLine = line.newLine == nil && newLinesPresent.contains(lineNo)
                    if !deferToNewLine {
                        anchored = candidates
                        emittedCommentLines.insert(lineNo)
                    }
                }

                let kind: CodeLineItem.Kind
                switch line.kind {
                case .added: kind = .added
                case .removed: kind = .removed
                case .context, .hunk: kind = .context
                }

                rows.append(
                    .line(
                        CodeLineItem(
                            id: line.id,
                            kind: kind,
                            lineNumber: lineNo,
                            lineNumberText: line.lineNumberText,
                            rawText: line.text,
                            displayText: line.displayText,
                            isASCII: line.isASCII,
                            columnCount: line.columnCount,
                            hasComments: !anchored.isEmpty
                        )
                    )
                )
                for pin in anchored {
                    rows.append(.comment(pin))
                }
            }
        }

        return CodeReviewSection(
            path: file.path,
            fileName: file.fileName,
            directory: file.directory,
            added: file.added,
            removed: file.removed,
            totalLineCount: file.lines.count,
            commentCount: commentCount,
            isCollapsed: false,
            showsHeader: true,
            maxLineColumns: file.maxLineColumns,
            widestLineText: file.widestLineText,
            lineNumberDigits: file.maxLineNumberDigits,
            rows: rows
        )
    }

    private static func buildFileSection(
        file: SessionFileContent,
        bucket: FilePinBucket?
    ) -> CodeReviewSection {
        let commentCount = bucket?.total ?? 0
        let lineComments = bucket?.byLine ?? [:]
        var rows: [CodeReviewRow] = []
        rows.reserveCapacity(file.lines.count + commentCount + 2)

        if let filePins = bucket?.fileLevel {
            for pin in filePins {
                rows.append(.comment(pin))
            }
        }
        if file.truncated {
            rows.append(.notice("Large file — showing first 1 MB."))
        }

        let count = file.lines.count
        for idx in 0..<count {
            let lineNo = UInt32(idx + 1)
            let anchored = lineComments[lineNo] ?? []
            let raw = file.lines[idx]
            let display = idx < file.displayLines.count ? file.displayLines[idx] : raw
            let isASCII = idx < file.lineIsASCII.count ? file.lineIsASCII[idx] : display.utf8.allSatisfy { $0 < 0x80 }
            let cols = idx < file.lineColumnCounts.count ? file.lineColumnCounts[idx] : (isASCII ? display.utf8.count : display.count)

            rows.append(
                .line(
                    CodeLineItem(
                        id: idx,
                        kind: .plain,
                        lineNumber: lineNo,
                        lineNumberText: String(lineNo),
                        rawText: raw,
                        displayText: display,
                        isASCII: isASCII,
                        columnCount: cols,
                        hasComments: !anchored.isEmpty
                    )
                )
            )
            for pin in anchored {
                rows.append(.comment(pin))
            }
        }

        return CodeReviewSection(
            path: file.path,
            fileName: (file.path as NSString).lastPathComponent,
            directory: {
                let d = (file.path as NSString).deletingLastPathComponent
                return d.isEmpty || d == "." ? "" : d
            }(),
            added: 0,
            removed: 0,
            totalLineCount: count,
            commentCount: commentCount,
            isCollapsed: false,
            showsHeader: false,
            maxLineColumns: file.maxLineColumns,
            widestLineText: file.widestLineText,
            lineNumberDigits: file.maxLineNumberDigits,
            rows: rows
        )
    }
}

// MARK: - Native UIKit Diff & File Viewer (`UITableView`)

/// High-performance `UITableView`-backed viewer for both multi-file git diffs
/// and single workspace files.
///
/// Key smoothness guarantees:
/// - True `UITableViewCell` reuse with direct frame layout (no SwiftUI hosting
///   per line, no nested horizontal `ScrollView` + `LazyVStack`).
/// - Constant O(1) heights when unwrapped and cached exact CoreText heights
///   with an O(1) ASCII single-line fast path when wrapped -> zero scroll jumps.
/// - Sticky section headers per file in PR diff mode.
/// - Per-file pinned-gutter horizontal panning with 120Hz `CADisplayLink`
///   deceleration and substring windowing for huge unwrapped lines.
/// - Guards `updateUIView` against unrelated `AppModel` streaming updates.
struct CodeReviewTableView: UIViewRepresentable {
    let document: CodeReviewDocument
    let documentRevision: Int
    let collapsedFiles: Set<String>
    let activePins: [ReviewPinModel]
    let wrapLines: Bool
    let canReview: Bool
    let jumpRequest: DiffJumpRequest?

    var onSelectLine: (_ path: String, _ line: UInt32, _ snippet: String?) -> Void
    var onToggleCollapse: (_ path: String) -> Void
    var onCommentFile: (_ path: String) -> Void
    var onRemovePin: (_ pinId: String) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeUIView(context: Context) -> CodeReviewContainerView {
        let container = CodeReviewContainerView()
        context.coordinator.attach(to: container)
        context.coordinator.sync(from: self, forceReload: true)
        return container
    }

    func updateUIView(_ uiView: CodeReviewContainerView, context: Context) {
        context.coordinator.sync(from: self, forceReload: false)
    }

    static func dismantleUIView(_ uiView: CodeReviewContainerView, coordinator: Coordinator) {
        coordinator.tearDown()
    }

    // MARK: - Coordinator

    @MainActor
    final class Coordinator: NSObject, UITableViewDataSource, UITableViewDelegate, UIGestureRecognizerDelegate {
        private struct RowCacheKey: Hashable {
            let section: Int
            let row: Int
        }

        private struct Metrics {
            var codeFont: UIFont
            var lineNumFont: UIFont
            var prefixFont: UIFont
            var hunkFont: UIFont
            var commentFont: UIFont
            var commentStatusFont: UIFont
            var fileNameFont: UIFont
            var directoryFont: UIFont
            var statsFont: UIFont
            var noticeFont: UIFont
            var charWidth: CGFloat
            var lineNumCharWidth: CGFloat
            var codeLineHeight: CGFloat
            var singleLineHeight: CGFloat
            var hunkRowHeight: CGFloat
            var wrapParagraphStyle: NSParagraphStyle

            static let codeVerticalPadding: CGFloat = 3
            static let codeLeadingPad: CGFloat = 6
            static let codeTrailingPad: CGFloat = 10

            static func make() -> Metrics {
                let codeFont = UIFontMetrics(forTextStyle: .caption1).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 12, weight: .regular)
                )
                let lineNumFont = UIFontMetrics(forTextStyle: .caption2).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                )
                let prefixFont = UIFontMetrics(forTextStyle: .caption1).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 12, weight: .semibold)
                )
                let hunkFont = UIFontMetrics(forTextStyle: .caption2).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                )
                let commentFont = UIFont.preferredFont(forTextStyle: .footnote)
                let commentStatusFont = UIFont.preferredFont(forTextStyle: .caption2)
                let fileNameFont = UIFontMetrics(forTextStyle: .subheadline).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 13.5, weight: .semibold)
                )
                let directoryFont = UIFontMetrics(forTextStyle: .caption2).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                )
                let statsFont = UIFontMetrics(forTextStyle: .caption2).scaledFont(
                    for: UIFont.monospacedSystemFont(ofSize: 11, weight: .semibold)
                )
                let noticeFont = UIFont.preferredFont(forTextStyle: .footnote)

                let codeSample = ("MMMMMMMMMM" as NSString).size(withAttributes: [.font: codeFont]).width
                let charWidth = max(1, codeSample / 10.0)
                let numSample = ("0000000000" as NSString).size(withAttributes: [.font: lineNumFont]).width
                let lineNumCharWidth = max(1, numSample / 10.0)
                let codeLineHeight = ceil(codeFont.lineHeight)
                let singleLineHeight = codeLineHeight + codeVerticalPadding * 2
                let hunkRowHeight = ceil(hunkFont.lineHeight) + 10

                let para = NSMutableParagraphStyle()
                para.lineBreakMode = .byWordWrapping
                para.lineBreakStrategy = []

                return Metrics(
                    codeFont: codeFont,
                    lineNumFont: lineNumFont,
                    prefixFont: prefixFont,
                    hunkFont: hunkFont,
                    commentFont: commentFont,
                    commentStatusFont: commentStatusFont,
                    fileNameFont: fileNameFont,
                    directoryFont: directoryFont,
                    statsFont: statsFont,
                    noticeFont: noticeFont,
                    charWidth: charWidth,
                    lineNumCharWidth: lineNumCharWidth,
                    codeLineHeight: codeLineHeight,
                    singleLineHeight: singleLineHeight,
                    hunkRowHeight: hunkRowHeight,
                    wrapParagraphStyle: para
                )
            }
        }

        private var parent: CodeReviewTableView
        private weak var container: CodeReviewContainerView?
        private var metrics = Metrics.make()

        private var sections: [CodeReviewSection] = []
        private var lastDocumentRevision: Int = -1
        private var lastCollapsedFiles: Set<String> = []
        private var lastActivePins: [ReviewPinModel] = []
        private var lastWrapLines: Bool = true
        private var lastCanReview: Bool = false
        private var lastHandledJump: DiffJumpRequest?

        private var wrappedHeightCache: [RowCacheKey: CGFloat] = [:]
        private var commentHeightCache: [String: CGFloat] = [:]
        private var sectionContentWidthCache: [Int: CGFloat] = [:]
        private var cachedTableWidth: CGFloat = 0

        // Per-section horizontal scroll offsets (only active when wrapLines == false)
        private var horizontalOffsets: [Int: CGFloat] = [:]
        private lazy var horizontalPan: UIPanGestureRecognizer = {
            let pan = UIPanGestureRecognizer(target: self, action: #selector(handleHorizontalPan(_:)))
            pan.delegate = self
            pan.maximumNumberOfTouches = 1
            return pan
        }()
        private var activePanSection: Int?
        private var panStartOffset: CGFloat = 0

        private var displayLink: CADisplayLink?
        private var displayLinkProxy: DisplayLinkProxy?
        private var decelerationSection: Int?
        private var decelerationVelocity: CGFloat = 0
        private var lastStepTimestamp: CFTimeInterval = 0
        private var indicatorHideWork: DispatchWorkItem?

        private let summaryHeaderView = CodeReviewSummaryHeaderView()

        init(parent: CodeReviewTableView) {
            self.parent = parent
            super.init()
        }

        func tearDown() {
            stopDeceleration()
            indicatorHideWork?.cancel()
            indicatorHideWork = nil
        }

        func attach(to container: CodeReviewContainerView) {
            self.container = container
            let tv = container.tableView
            tv.dataSource = self
            tv.delegate = self
            tv.register(CodeLineCell.self, forCellReuseIdentifier: CodeLineCell.reuseId)
            tv.register(CodeHunkCell.self, forCellReuseIdentifier: CodeHunkCell.reuseId)
            tv.register(CodeReviewCommentCell.self, forCellReuseIdentifier: CodeReviewCommentCell.reuseId)
            tv.register(CodeNoticeCell.self, forCellReuseIdentifier: CodeNoticeCell.reuseId)
            tv.register(
                CodeReviewFileHeaderView.self,
                forHeaderFooterViewReuseIdentifier: CodeReviewFileHeaderView.reuseId
            )

            tv.addGestureRecognizer(horizontalPan)
            tv.panGestureRecognizer.require(toFail: horizontalPan)

            container.onWidthChanged = { [weak self] newWidth in
                self?.handleWidthChange(newWidth)
            }
            container.onDynamicTypeChanged = { [weak self] in
                self?.handleDynamicTypeChange()
            }
            container.onDetachFromWindow = { [weak self] in
                self?.tearDown()
            }
        }

        func sync(from newParent: CodeReviewTableView, forceReload: Bool) {
            parent = newParent

            let docChanged = forceReload || newParent.documentRevision != lastDocumentRevision
            let collapsedChanged = forceReload || newParent.collapsedFiles != lastCollapsedFiles
            let pinsChanged = forceReload || newParent.activePins != lastActivePins
            let wrapChanged = forceReload || newParent.wrapLines != lastWrapLines
            let reviewChanged = forceReload || newParent.canReview != lastCanReview
            let hasPendingJump = newParent.jumpRequest != nil && newParent.jumpRequest != lastHandledJump

            guard docChanged || collapsedChanged || pinsChanged || wrapChanged || reviewChanged || hasPendingJump else {
                return
            }

            let tv = container?.tableView

            // If the user collapsed a single sticky file while scrolled partway into it,
            // capture its section top so we keep the collapsed header in view afterward.
            var collapsedAnchor: (section: Int, minY: CGFloat)? = nil
            if collapsedChanged && !docChanged && !wrapChanged, let tv {
                let newlyCollapsed = newParent.collapsedFiles.subtracting(lastCollapsedFiles)
                if newlyCollapsed.count == 1, let path = newlyCollapsed.first,
                   let idx = sections.firstIndex(where: { $0.path == path })
                {
                    let top = tv.rect(forSection: idx).minY
                    let visibleTop = tv.contentOffset.y + tv.adjustedContentInset.top
                    if visibleTop > top {
                        collapsedAnchor = (idx, top)
                    }
                }
            }

            // Preserve the top visible line when toggling wrap mode.
            let wrapAnchor: IndexPath? = (wrapChanged && !docChanged)
                ? tv?.indexPathsForVisibleRows?.first
                : nil

            if docChanged || collapsedChanged || pinsChanged {
                sections = CodeReviewSectionBuilder.build(
                    document: newParent.document,
                    collapsedFiles: newParent.collapsedFiles,
                    activePins: newParent.activePins
                )
                wrappedHeightCache.removeAll(keepingCapacity: true)
                commentHeightCache.removeAll(keepingCapacity: true)
                if docChanged {
                    sectionContentWidthCache.removeAll(keepingCapacity: true)
                    horizontalOffsets.removeAll(keepingCapacity: true)
                    stopDeceleration()
                    container?.setHorizontalIndicator(visible: false, fraction: 0, viewportRatio: 1)
                }
            }

            if wrapChanged {
                wrappedHeightCache.removeAll(keepingCapacity: true)
                horizontalOffsets.removeAll(keepingCapacity: true)
                stopDeceleration()
                horizontalPan.isEnabled = !newParent.wrapLines
                container?.setHorizontalIndicator(visible: false, fraction: 0, viewportRatio: 1)
            }

            lastDocumentRevision = newParent.documentRevision
            lastCollapsedFiles = newParent.collapsedFiles
            lastActivePins = newParent.activePins
            lastWrapLines = newParent.wrapLines
            lastCanReview = newParent.canReview

            if docChanged || reviewChanged || forceReload {
                updateTableHeader()
            }

            if let tv, (docChanged || collapsedChanged || pinsChanged || wrapChanged || reviewChanged) {
                tv.reloadData()

                if let collapsedAnchor {
                    tv.layoutIfNeeded()
                    let minY = -tv.adjustedContentInset.top
                    let maxY = max(minY, tv.contentSize.height + tv.adjustedContentInset.bottom - tv.bounds.height)
                    let targetY = min(maxY, max(minY, collapsedAnchor.minY - tv.adjustedContentInset.top))
                    tv.setContentOffset(CGPoint(x: 0, y: targetY), animated: false)
                } else if let anchor = wrapAnchor,
                          anchor.section < sections.count,
                          anchor.row < sections[anchor.section].rows.count
                {
                    tv.scrollToRow(at: anchor, at: .top, animated: false)
                }
            }

            if let jump = newParent.jumpRequest, jump != lastHandledJump {
                lastHandledJump = jump
                performJump(toPath: jump.sectionPath)
            }
        }

        private func performJump(toPath path: String) {
            guard let tv = container?.tableView,
                  let sectionIdx = sections.firstIndex(where: { $0.path == path })
            else { return }
            stopDeceleration()
            if !sections[sectionIdx].rows.isEmpty {
                tv.scrollToRow(at: IndexPath(row: 0, section: sectionIdx), at: .top, animated: true)
            } else {
                let rect = tv.rect(forSection: sectionIdx)
                let y = max(-tv.adjustedContentInset.top, rect.minY - tv.adjustedContentInset.top)
                tv.setContentOffset(CGPoint(x: 0, y: y), animated: true)
            }
        }

        private func updateTableHeader() {
            guard let tv = container?.tableView else { return }
            let width = max(tv.bounds.width, 320)

            switch parent.document {
            case let .diff(data):
                let totalAdded = data.files.reduce(0) { $0 + $1.added }
                let totalRemoved = data.files.reduce(0) { $0 + $1.removed }
                summaryHeaderView.configureDiff(
                    fileCount: data.files.count,
                    added: totalAdded,
                    removed: totalRemoved,
                    truncated: data.truncated,
                    showHint: parent.canReview
                )
                let h = summaryHeaderView.preferredHeight(forWidth: width)
                summaryHeaderView.frame = CGRect(x: 0, y: 0, width: width, height: h)
                tv.tableHeaderView = summaryHeaderView
            case .file:
                if parent.canReview {
                    summaryHeaderView.configureFileHint()
                    let h = summaryHeaderView.preferredHeight(forWidth: width)
                    summaryHeaderView.frame = CGRect(x: 0, y: 0, width: width, height: h)
                    tv.tableHeaderView = summaryHeaderView
                } else {
                    tv.tableHeaderView = nil
                }
            }
        }

        private func handleWidthChange(_ newWidth: CGFloat) {
            guard newWidth > 0 else { return }
            cachedTableWidth = newWidth
            wrappedHeightCache.removeAll(keepingCapacity: true)
            commentHeightCache.removeAll(keepingCapacity: true)
            updateTableHeader()

            // Clamp any active per-section horizontal offsets to the new viewport width.
            for (sec, oldOffset) in horizontalOffsets where sec < sections.count {
                let maxOff = maxHorizontalOffset(for: sec)
                if oldOffset > maxOff {
                    horizontalOffsets[sec] = maxOff
                }
            }
            container?.tableView.reloadData()
        }

        private func handleDynamicTypeChange() {
            metrics = Metrics.make()
            wrappedHeightCache.removeAll(keepingCapacity: true)
            commentHeightCache.removeAll(keepingCapacity: true)
            sectionContentWidthCache.removeAll(keepingCapacity: true)
            updateTableHeader()
            container?.tableView.reloadData()
        }

        // MARK: - Layout & Height Math

        private var effectiveTableWidth: CGFloat {
            if let w = container?.tableView.bounds.width, w > 0 {
                return w
            }
            return cachedTableWidth > 0 ? cachedTableWidth : 390
        }

        private func gutterWidth(for section: CodeReviewSection) -> CGFloat {
            let digits = max(3, section.lineNumberDigits)
            let numberWidth = ceil(CGFloat(digits) * metrics.lineNumCharWidth) + 12
            let prefixWidth: CGFloat = section.showsHeader ? 16 : 6
            return numberWidth + prefixWidth
        }

        private func codeTextWidth(for section: CodeReviewSection) -> CGFloat {
            let gw = gutterWidth(for: section)
            return max(60, effectiveTableWidth - gw - Metrics.codeLeadingPad - Metrics.codeTrailingPad)
        }

        private func sectionContentWidth(for sectionIndex: Int) -> CGFloat {
            if let cached = sectionContentWidthCache[sectionIndex] {
                return cached
            }
            guard sectionIndex < sections.count else { return 0 }
            let section = sections[sectionIndex]
            let measured: CGFloat
            if section.widestLineText.isEmpty {
                measured = 0
            } else if section.widestLineText.utf8.allSatisfy({ $0 < 0x80 }) {
                measured = ceil(CGFloat(section.maxLineColumns) * metrics.charWidth)
            } else {
                let size = (section.widestLineText as NSString).size(withAttributes: [.font: metrics.codeFont])
                measured = ceil(size.width)
            }
            let clamped = min(measured, 20_000)
            sectionContentWidthCache[sectionIndex] = clamped
            return clamped
        }

        private func maxHorizontalOffset(for sectionIndex: Int) -> CGFloat {
            guard sectionIndex < sections.count else { return 0 }
            let section = sections[sectionIndex]
            let viewport = codeTextWidth(for: section)
            let content = sectionContentWidth(for: sectionIndex)
            return max(0, ceil(content - viewport))
        }

        private func exactRowHeight(at indexPath: IndexPath) -> CGFloat {
            let section = sections[indexPath.section]
            switch section.rows[indexPath.row] {
            case .hunk:
                return metrics.hunkRowHeight
            case .notice:
                return 36
            case let .comment(pin):
                if let cached = commentHeightCache[pin.pinId] {
                    return cached
                }
                let h = CodeReviewCommentCell.preferredHeight(
                    for: pin,
                    width: effectiveTableWidth,
                    noteFont: metrics.commentFont,
                    statusFont: metrics.commentStatusFont
                )
                commentHeightCache[pin.pinId] = h
                return h
            case let .line(item):
                if !parent.wrapLines {
                    return metrics.singleLineHeight
                }
                let availWidth = codeTextWidth(for: section)
                let safeSingleLineCols = max(1, Int(floor(availWidth / metrics.charWidth)) - 1)
                if item.isASCII && item.columnCount <= safeSingleLineCols {
                    return metrics.singleLineHeight
                }
                let key = RowCacheKey(section: indexPath.section, row: indexPath.row)
                if let cached = wrappedHeightCache[key] {
                    return cached
                }
                let text = item.displayText.isEmpty ? " " : item.displayText
                let rect = (text as NSString).boundingRect(
                    with: CGSize(width: availWidth, height: .greatestFiniteMagnitude),
                    options: [.usesLineFragmentOrigin, .usesFontLeading],
                    attributes: [
                        .font: metrics.codeFont,
                        .paragraphStyle: metrics.wrapParagraphStyle,
                    ],
                    context: nil
                )
                let h = max(metrics.singleLineHeight, ceil(rect.height) + 1 + Metrics.codeVerticalPadding * 2)
                wrappedHeightCache[key] = h
                return h
            }
        }

        private func estimatedRowHeight(at indexPath: IndexPath) -> CGFloat {
            let section = sections[indexPath.section]
            switch section.rows[indexPath.row] {
            case .hunk:
                return metrics.hunkRowHeight
            case .notice:
                return 36
            case let .comment(pin):
                if let cached = commentHeightCache[pin.pinId] {
                    return cached
                }
                let h = CodeReviewCommentCell.preferredHeight(
                    for: pin,
                    width: effectiveTableWidth,
                    noteFont: metrics.commentFont,
                    statusFont: metrics.commentStatusFont
                )
                commentHeightCache[pin.pinId] = h
                return h
            case let .line(item):
                if !parent.wrapLines {
                    return metrics.singleLineHeight
                }
                let availWidth = codeTextWidth(for: section)
                let safeSingleLineCols = max(1, Int(floor(availWidth / metrics.charWidth)) - 1)
                if item.isASCII && item.columnCount <= safeSingleLineCols {
                    return metrics.singleLineHeight
                }
                let key = RowCacheKey(section: indexPath.section, row: indexPath.row)
                if let cached = wrappedHeightCache[key] {
                    return cached
                }
                let approxLines = max(1, ceil(Double(item.columnCount) / Double(safeSingleLineCols)))
                return ceil(CGFloat(approxLines) * metrics.codeLineHeight) + Metrics.codeVerticalPadding * 2
            }
        }

        // MARK: - UITableViewDataSource

        func numberOfSections(in tableView: UITableView) -> Int {
            sections.count
        }

        func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
            sections[section].rows.count
        }

        func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
            let section = sections[indexPath.section]
            switch section.rows[indexPath.row] {
            case let .hunk(text):
                let cell = tableView.dequeueReusableCell(withIdentifier: CodeHunkCell.reuseId, for: indexPath) as! CodeHunkCell
                cell.configure(text: text, font: metrics.hunkFont)
                return cell

            case let .notice(text):
                let cell = tableView.dequeueReusableCell(withIdentifier: CodeNoticeCell.reuseId, for: indexPath) as! CodeNoticeCell
                cell.configure(text: text, font: metrics.noticeFont)
                return cell

            case let .comment(pin):
                let cell = tableView.dequeueReusableCell(withIdentifier: CodeReviewCommentCell.reuseId, for: indexPath) as! CodeReviewCommentCell
                cell.configure(
                    pin: pin,
                    noteFont: metrics.commentFont,
                    statusFont: metrics.commentStatusFont
                ) { [weak self] in
                    self?.parent.onRemovePin(pin.pinId)
                }
                return cell

            case let .line(item):
                let cell = tableView.dequeueReusableCell(withIdentifier: CodeLineCell.reuseId, for: indexPath) as! CodeLineCell
                let offset = parent.wrapLines ? 0 : (horizontalOffsets[indexPath.section] ?? 0)
                cell.configure(
                    item: item,
                    sectionIndex: indexPath.section,
                    gutterWidth: gutterWidth(for: section),
                    showsDiffPrefix: section.showsHeader,
                    wrapLines: parent.wrapLines,
                    horizontalOffset: offset,
                    canReview: parent.canReview,
                    codeFont: metrics.codeFont,
                    lineNumFont: metrics.lineNumFont,
                    prefixFont: metrics.prefixFont,
                    charWidth: metrics.charWidth
                )
                return cell
            }
        }

        // MARK: - UITableViewDelegate

        func tableView(_ tableView: UITableView, heightForRowAt indexPath: IndexPath) -> CGFloat {
            exactRowHeight(at: indexPath)
        }

        func tableView(_ tableView: UITableView, estimatedHeightForRowAt indexPath: IndexPath) -> CGFloat {
            estimatedRowHeight(at: indexPath)
        }

        func tableView(_ tableView: UITableView, viewForHeaderInSection section: Int) -> UIView? {
            let sec = sections[section]
            guard sec.showsHeader else { return nil }
            let header = tableView.dequeueReusableHeaderFooterView(
                withIdentifier: CodeReviewFileHeaderView.reuseId
            ) as! CodeReviewFileHeaderView
            let path = sec.path
            header.configure(
                section: sec,
                canReview: parent.canReview,
                fileNameFont: metrics.fileNameFont,
                directoryFont: metrics.directoryFont,
                statsFont: metrics.statsFont,
                onToggleCollapse: { [weak self] in
                    self?.parent.onToggleCollapse(path)
                },
                onCommentFile: { [weak self] in
                    self?.parent.onCommentFile(path)
                }
            )
            return header
        }

        func tableView(_ tableView: UITableView, heightForHeaderInSection section: Int) -> CGFloat {
            let sec = sections[section]
            guard sec.showsHeader else { return 0 }
            let base: CGFloat = sec.directory.isEmpty
                ? ceil(metrics.fileNameFont.lineHeight) + 22
                : ceil(metrics.fileNameFont.lineHeight) + ceil(metrics.directoryFont.lineHeight) + 20
            return max(44, base)
        }

        func tableView(_ tableView: UITableView, estimatedHeightForHeaderInSection section: Int) -> CGFloat {
            self.tableView(tableView, heightForHeaderInSection: section)
        }

        func tableView(_ tableView: UITableView, heightForFooterInSection section: Int) -> CGFloat {
            0
        }

        func tableView(_ tableView: UITableView, shouldHighlightRowAt indexPath: IndexPath) -> Bool {
            guard parent.canReview else { return false }
            if case .line = sections[indexPath.section].rows[indexPath.row] {
                return true
            }
            return false
        }

        func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
            tableView.deselectRow(at: indexPath, animated: true)
            guard parent.canReview else { return }
            let sec = sections[indexPath.section]
            guard case let .line(item) = sec.rows[indexPath.row] else { return }
            let trimmed = item.rawText.trimmingCharacters(in: .whitespaces)
            parent.onSelectLine(sec.path, item.lineNumber, trimmed.isEmpty ? nil : trimmed)
        }

        func tableView(
            _ tableView: UITableView,
            contextMenuConfigurationForRowAt indexPath: IndexPath,
            point: CGPoint
        ) -> UIContextMenuConfiguration? {
            let sec = sections[indexPath.section]
            guard case let .line(item) = sec.rows[indexPath.row] else { return nil }
            let path = sec.path
            let canReview = parent.canReview
            return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
                var actions: [UIAction] = []
                if canReview {
                    actions.append(
                        UIAction(title: "Add Review Comment", image: UIImage(systemName: "text.bubble")) { [weak self] _ in
                            let trimmed = item.rawText.trimmingCharacters(in: .whitespaces)
                            self?.parent.onSelectLine(path, item.lineNumber, trimmed.isEmpty ? nil : trimmed)
                        }
                    )
                }
                actions.append(
                    UIAction(title: "Copy Line", image: UIImage(systemName: "doc.on.doc")) { _ in
                        UIPasteboard.general.string = item.rawText
                    }
                )
                return UIMenu(children: actions)
            }
        }

        func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
            stopDeceleration()
        }

        // MARK: - Per-Section Horizontal Pan (Wrap OFF)

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard gestureRecognizer === horizontalPan,
                  !parent.wrapLines,
                  let tv = container?.tableView
            else { return false }

            let velocity = horizontalPan.velocity(in: tv)
            guard abs(velocity.x) > abs(velocity.y) * 1.35 else { return false }

            let location = horizontalPan.location(in: tv)
            // Keep left-edge back-swipe responsive inside NavigationStack (Files detail).
            if location.x < 36 && velocity.x > 0 { return false }

            guard let indexPath = tv.indexPathForRow(at: location),
                  indexPath.section < sections.count,
                  case .line = sections[indexPath.section].rows[indexPath.row]
            else { return false }

            let maxOffset = maxHorizontalOffset(for: indexPath.section)
            guard maxOffset > 0 else { return false }

            let current = horizontalOffsets[indexPath.section] ?? 0
            // At column 0, ignore rightward swipes so edge/back gestures pass through cleanly.
            if current <= 0.5 && velocity.x > 0 { return false }

            activePanSection = indexPath.section
            panStartOffset = current
            return true
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            false
        }

        @objc private func handleHorizontalPan(_ recognizer: UIPanGestureRecognizer) {
            guard let tv = container?.tableView,
                  let section = activePanSection,
                  section < sections.count
            else { return }

            let maxOffset = maxHorizontalOffset(for: section)
            switch recognizer.state {
            case .began:
                stopDeceleration()
            case .changed:
                let tx = recognizer.translation(in: tv).x
                let clamped = min(max(0, panStartOffset - tx), maxOffset)
                applyHorizontalOffset(clamped, toSection: section, maxOffset: maxOffset)
            case .ended, .cancelled:
                let vx = recognizer.velocity(in: tv).x
                let offsetVelocity = -vx
                activePanSection = nil
                if abs(offsetVelocity) > 40 && maxOffset > 0 {
                    startDeceleration(section: section, velocity: offsetVelocity)
                } else {
                    scheduleIndicatorFadeOut()
                }
            default:
                activePanSection = nil
            }
        }

        private func applyHorizontalOffset(_ offset: CGFloat, toSection section: Int, maxOffset: CGFloat) {
            horizontalOffsets[section] = offset
            guard let tv = container?.tableView else { return }
            for cell in tv.visibleCells {
                if let codeCell = cell as? CodeLineCell, codeCell.sectionIndex == section {
                    codeCell.applyHorizontalOffset(offset)
                }
            }
            if maxOffset > 0 {
                let viewport = codeTextWidth(for: sections[section])
                let total = viewport + maxOffset
                let ratio = min(1, max(0.08, viewport / max(1, total)))
                let fraction = min(1, max(0, offset / maxOffset))
                container?.setHorizontalIndicator(visible: true, fraction: fraction, viewportRatio: ratio)
            }
        }

        private func startDeceleration(section: Int, velocity: CGFloat) {
            stopDeceleration()
            decelerationSection = section
            decelerationVelocity = velocity
            lastStepTimestamp = CACurrentMediaTime()

            let proxy = DisplayLinkProxy()
            proxy.target = self
            displayLinkProxy = proxy
            let link = CADisplayLink(target: proxy, selector: #selector(DisplayLinkProxy.step(_:)))
            link.add(to: .main, forMode: .common)
            displayLink = link
        }

        fileprivate func stepDeceleration(_ link: CADisplayLink) {
            guard let section = decelerationSection, section < sections.count else {
                stopDeceleration()
                return
            }
            let now = CACurrentMediaTime()
            let dt = min(max(now - lastStepTimestamp, 1.0 / 240.0), 1.0 / 20.0)
            lastStepTimestamp = now

            let maxOffset = maxHorizontalOffset(for: section)
            let current = horizontalOffsets[section] ?? 0
            let next = current + decelerationVelocity * CGFloat(dt)
            // Standard iOS UIScrollView.DecelerationRate.normal decay (0.998 / ms).
            decelerationVelocity *= CGFloat(pow(0.998, dt * 1000.0))

            if next <= 0 {
                applyHorizontalOffset(0, toSection: section, maxOffset: maxOffset)
                stopDeceleration()
                scheduleIndicatorFadeOut()
                return
            }
            if next >= maxOffset {
                applyHorizontalOffset(maxOffset, toSection: section, maxOffset: maxOffset)
                stopDeceleration()
                scheduleIndicatorFadeOut()
                return
            }

            applyHorizontalOffset(next, toSection: section, maxOffset: maxOffset)
            if abs(decelerationVelocity) < 15 {
                stopDeceleration()
                scheduleIndicatorFadeOut()
            }
        }

        private func stopDeceleration() {
            displayLink?.invalidate()
            displayLink = nil
            displayLinkProxy = nil
            decelerationSection = nil
            decelerationVelocity = 0
        }

        private func scheduleIndicatorFadeOut() {
            indicatorHideWork?.cancel()
            let item = DispatchWorkItem { [weak self] in
                self?.container?.setHorizontalIndicator(visible: false, fraction: 0, viewportRatio: 1)
            }
            indicatorHideWork = item
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.65, execute: item)
        }
    }
}

@MainActor
private final class DisplayLinkProxy: NSObject {
    weak var target: CodeReviewTableView.Coordinator?

    @objc func step(_ link: CADisplayLink) {
        target?.stepDeceleration(link)
    }
}

// MARK: - Container View

final class CodeReviewContainerView: UIView {
    let tableView: UITableView
    private let indicatorTrack = UIView()
    private let indicatorThumb = UIView()
    private var lastLaidOutWidth: CGFloat = 0
    private var indicatorFraction: CGFloat = 0
    private var indicatorRatio: CGFloat = 1
    private var indicatorVisible = false

    var onWidthChanged: ((CGFloat) -> Void)?
    var onDynamicTypeChanged: (() -> Void)?
    var onDetachFromWindow: (() -> Void)?

    override init(frame: CGRect) {
        tableView = UITableView(frame: .zero, style: .plain)
        super.init(frame: frame)

        backgroundColor = .systemGroupedBackground

        tableView.backgroundColor = .systemGroupedBackground
        tableView.separatorStyle = .none
        tableView.sectionHeaderTopPadding = 0
        tableView.cellLayoutMarginsFollowReadableWidth = false
        tableView.keyboardDismissMode = .interactive
        tableView.showsHorizontalScrollIndicator = false
        tableView.showsVerticalScrollIndicator = true
        tableView.alwaysBounceVertical = true
        tableView.contentInset = UIEdgeInsets(top: 0, left: 0, bottom: 20, right: 0)
        tableView.contentInsetAdjustmentBehavior = .automatic
        addSubview(tableView)

        indicatorTrack.backgroundColor = UIColor.white.withAlphaComponent(0.08)
        indicatorTrack.layer.cornerRadius = 1.5
        indicatorTrack.isUserInteractionEnabled = false
        indicatorTrack.alpha = 0
        addSubview(indicatorTrack)

        indicatorThumb.backgroundColor = UIColor.white.withAlphaComponent(0.45)
        indicatorThumb.layer.cornerRadius = 1.5
        indicatorThumb.isUserInteractionEnabled = false
        indicatorTrack.addSubview(indicatorThumb)

        _ = registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: CodeReviewContainerView, _) in
            view.onDynamicTypeChanged?()
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            onDetachFromWindow?()
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        tableView.frame = bounds
        layoutIndicator()

        if abs(bounds.width - lastLaidOutWidth) > 0.5 && bounds.width > 0 {
            lastLaidOutWidth = bounds.width
            onWidthChanged?(bounds.width)
        }
    }

    func setHorizontalIndicator(visible: Bool, fraction: CGFloat, viewportRatio: CGFloat) {
        indicatorFraction = fraction
        indicatorRatio = viewportRatio
        layoutIndicator()
        guard indicatorVisible != visible else { return }
        indicatorVisible = visible
        UIView.animate(withDuration: visible ? 0.12 : 0.28, delay: 0, options: [.beginFromCurrentState, .allowUserInteraction]) {
            self.indicatorTrack.alpha = visible ? 1 : 0
        }
    }

    private func layoutIndicator() {
        let trackPad: CGFloat = 16
        let trackWidth = max(40, bounds.width - trackPad * 2)
        let bottomOffset = max(safeAreaInsets.bottom, 6) + 4
        indicatorTrack.frame = CGRect(
            x: trackPad,
            y: bounds.height - bottomOffset - 3,
            width: trackWidth,
            height: 3
        )
        let thumbWidth = max(28, trackWidth * indicatorRatio)
        let maxTravel = max(0, trackWidth - thumbWidth)
        indicatorThumb.frame = CGRect(
            x: maxTravel * indicatorFraction,
            y: 0,
            width: thumbWidth,
            height: 3
        )
    }
}

// MARK: - Table Summary Header

private final class CodeReviewSummaryHeaderView: UIView {
    private let statsLabel = UILabel()
    private let truncatedLabel = UILabel()
    private let hintLabel = UILabel()
    private var showsStatsRow = false
    private var showsHint = false
    private var showsTruncated = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .systemGroupedBackground

        statsLabel.numberOfLines = 1
        addSubview(statsLabel)

        truncatedLabel.text = "Truncated"
        truncatedLabel.font = UIFontMetrics(forTextStyle: .caption2).scaledFont(
            for: UIFont.systemFont(ofSize: 11, weight: .semibold)
        )
        truncatedLabel.textColor = .systemOrange
        truncatedLabel.textAlignment = .right
        addSubview(truncatedLabel)

        hintLabel.text = "Tap any line to leave a review comment."
        hintLabel.font = UIFont.preferredFont(forTextStyle: .footnote)
        hintLabel.textColor = .secondaryLabel
        hintLabel.numberOfLines = 0
        addSubview(hintLabel)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configureDiff(fileCount: Int, added: Int, removed: Int, truncated: Bool, showHint: Bool) {
        showsStatsRow = true
        showsHint = showHint
        showsTruncated = truncated

        let mediumFont = UIFontMetrics(forTextStyle: .footnote).scaledFont(
            for: UIFont.systemFont(ofSize: 13, weight: .medium)
        )
        let monoFont = UIFontMetrics(forTextStyle: .footnote).scaledFont(
            for: UIFont.monospacedSystemFont(ofSize: 13, weight: .semibold)
        )

        let text = NSMutableAttributedString(
            string: "\(fileCount) file\(fileCount == 1 ? "" : "s")",
            attributes: [.font: mediumFont, .foregroundColor: UIColor.secondaryLabel]
        )
        text.append(NSAttributedString(
            string: "   +\(added)",
            attributes: [.font: monoFont, .foregroundColor: UIColor.systemGreen]
        ))
        text.append(NSAttributedString(
            string: "  −\(removed)",
            attributes: [.font: monoFont, .foregroundColor: UIColor.systemRed]
        ))
        statsLabel.attributedText = text
        statsLabel.isHidden = false
        truncatedLabel.font = UIFontMetrics(forTextStyle: .caption2).scaledFont(
            for: UIFont.systemFont(ofSize: 11, weight: .semibold)
        )
        truncatedLabel.isHidden = !truncated
        hintLabel.font = UIFont.preferredFont(forTextStyle: .footnote)
        hintLabel.isHidden = !showHint
        setNeedsLayout()
    }

    func configureFileHint() {
        showsStatsRow = false
        showsHint = true
        showsTruncated = false
        statsLabel.isHidden = true
        truncatedLabel.isHidden = true
        hintLabel.font = UIFont.preferredFont(forTextStyle: .footnote)
        hintLabel.isHidden = false
        setNeedsLayout()
    }

    func preferredHeight(forWidth width: CGFloat) -> CGFloat {
        let usableWidth = max(120, width - 32)
        var y: CGFloat = 10
        if showsStatsRow {
            let statsH = ceil(UIFont.preferredFont(forTextStyle: .footnote).lineHeight) + 2
            y += statsH
        }
        if showsHint {
            if showsStatsRow { y += 5 }
            let hintSize = hintLabel.sizeThatFits(CGSize(width: usableWidth, height: .greatestFiniteMagnitude))
            y += ceil(hintSize.height)
        }
        return y + 10
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let pad: CGFloat = 16
        let usableWidth = max(0, bounds.width - pad * 2)
        var y: CGFloat = 10

        if showsStatsRow {
            let rowH = ceil(UIFont.preferredFont(forTextStyle: .footnote).lineHeight) + 2
            let truncW: CGFloat = showsTruncated ? ceil(truncatedLabel.intrinsicContentSize.width) + 8 : 0
            statsLabel.frame = CGRect(x: pad, y: y, width: max(0, usableWidth - truncW), height: rowH)
            truncatedLabel.frame = CGRect(x: bounds.width - pad - truncW, y: y, width: truncW, height: rowH)
            y += rowH
        }

        if showsHint {
            if showsStatsRow { y += 5 }
            let hintSize = hintLabel.sizeThatFits(CGSize(width: usableWidth, height: .greatestFiniteMagnitude))
            hintLabel.frame = CGRect(x: pad, y: y, width: usableWidth, height: ceil(hintSize.height))
        }
    }
}

// MARK: - Sticky File Section Header

private final class CodeReviewFileHeaderView: UITableViewHeaderFooterView {
    static let reuseId = "CodeReviewFileHeaderView"

    private let toggleButton = UIButton(type: .system)
    private let chevronView = UIImageView()
    private let fileNameLabel = UILabel()
    private let directoryLabel = UILabel()
    private let statsLabel = UILabel()
    private let commentBadgeLabel = UILabel()
    private let commentButton = UIButton(type: .system)
    private let topDivider = UIView()
    private let bottomDivider = UIView()

    private var hasDirectory = false
    private var hasCommentBadge = false
    private var showsCommentButton = false
    private var onToggleCollapse: (() -> Void)?
    private var onCommentFile: (() -> Void)?

    override init(reuseIdentifier: String?) {
        super.init(reuseIdentifier: reuseIdentifier)

        let bg = UIView()
        bg.backgroundColor = .tertiarySystemGroupedBackground
        backgroundView = bg

        toggleButton.backgroundColor = .clear
        toggleButton.addTarget(self, action: #selector(didTapToggle), for: .touchUpInside)
        contentView.addSubview(toggleButton)

        chevronView.tintColor = .secondaryLabel
        chevronView.contentMode = .scaleAspectFit
        chevronView.isUserInteractionEnabled = false
        contentView.addSubview(chevronView)

        fileNameLabel.textColor = .label
        fileNameLabel.numberOfLines = 1
        fileNameLabel.lineBreakMode = .byTruncatingMiddle
        fileNameLabel.isUserInteractionEnabled = false
        contentView.addSubview(fileNameLabel)

        directoryLabel.textColor = .secondaryLabel
        directoryLabel.numberOfLines = 1
        directoryLabel.lineBreakMode = .byTruncatingHead
        directoryLabel.isUserInteractionEnabled = false
        contentView.addSubview(directoryLabel)

        statsLabel.numberOfLines = 1
        statsLabel.textAlignment = .right
        statsLabel.isUserInteractionEnabled = false
        contentView.addSubview(statsLabel)

        commentBadgeLabel.textAlignment = .center
        commentBadgeLabel.textColor = .tintColor
        commentBadgeLabel.backgroundColor = UIColor.tintColor.withAlphaComponent(0.18)
        commentBadgeLabel.layer.masksToBounds = true
        commentBadgeLabel.isUserInteractionEnabled = false
        contentView.addSubview(commentBadgeLabel)

        let bubbleConfig = UIImage.SymbolConfiguration(pointSize: 14, weight: .regular)
        commentButton.setImage(UIImage(systemName: "text.bubble", withConfiguration: bubbleConfig), for: .normal)
        commentButton.tintColor = .tintColor
        commentButton.addTarget(self, action: #selector(didTapComment), for: .touchUpInside)
        contentView.addSubview(commentButton)

        topDivider.backgroundColor = .separator
        topDivider.isUserInteractionEnabled = false
        contentView.addSubview(topDivider)

        bottomDivider.backgroundColor = .separator
        bottomDivider.isUserInteractionEnabled = false
        contentView.addSubview(bottomDivider)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(
        section: CodeReviewSection,
        canReview: Bool,
        fileNameFont: UIFont,
        directoryFont: UIFont,
        statsFont: UIFont,
        onToggleCollapse: @escaping () -> Void,
        onCommentFile: @escaping () -> Void
    ) {
        self.onToggleCollapse = onToggleCollapse
        self.onCommentFile = onCommentFile
        self.showsCommentButton = canReview
        self.hasDirectory = !section.directory.isEmpty
        self.hasCommentBadge = section.commentCount > 0

        let chevronConfig = UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold)
        chevronView.image = UIImage(
            systemName: section.isCollapsed ? "chevron.right" : "chevron.down",
            withConfiguration: chevronConfig
        )

        fileNameLabel.font = fileNameFont
        fileNameLabel.text = section.fileName

        directoryLabel.font = directoryFont
        directoryLabel.text = section.directory
        directoryLabel.isHidden = !hasDirectory

        let stats = NSMutableAttributedString()
        if section.added > 0 {
            stats.append(NSAttributedString(
                string: "+\(section.added)",
                attributes: [.font: statsFont, .foregroundColor: UIColor.systemGreen]
            ))
        }
        if section.removed > 0 {
            if stats.length > 0 {
                stats.append(NSAttributedString(string: " ", attributes: [.font: statsFont]))
            }
            stats.append(NSAttributedString(
                string: "−\(section.removed)",
                attributes: [.font: statsFont, .foregroundColor: UIColor.systemRed]
            ))
        }
        statsLabel.attributedText = stats

        if hasCommentBadge {
            commentBadgeLabel.font = statsFont
            commentBadgeLabel.text = "\(section.commentCount)"
            commentBadgeLabel.isHidden = false
        } else {
            commentBadgeLabel.isHidden = true
        }

        commentButton.isHidden = !canReview
        commentButton.accessibilityLabel = "Comment on \(section.fileName)"
        toggleButton.accessibilityLabel = "\(section.fileName), \(section.isCollapsed ? "collapsed" : "expanded")"

        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let w = contentView.bounds.width
        let h = contentView.bounds.height
        let pixel: CGFloat = 1.0 / max(1, traitCollection.displayScale)

        topDivider.frame = CGRect(x: 0, y: 0, width: w, height: pixel)
        bottomDivider.frame = CGRect(x: 0, y: h - pixel, width: w, height: pixel)

        var trailingX = w - 10
        if showsCommentButton {
            let btnSize: CGFloat = 34
            commentButton.frame = CGRect(x: trailingX - btnSize, y: (h - btnSize) / 2, width: btnSize, height: btnSize)
            trailingX -= btnSize + 4
        } else {
            commentButton.frame = .zero
        }

        if hasCommentBadge {
            let badgeW = max(20, ceil(commentBadgeLabel.intrinsicContentSize.width) + 10)
            let badgeH: CGFloat = 18
            commentBadgeLabel.frame = CGRect(x: trailingX - badgeW, y: (h - badgeH) / 2, width: badgeW, height: badgeH)
            commentBadgeLabel.layer.cornerRadius = badgeH / 2
            trailingX -= badgeW + 6
        } else {
            commentBadgeLabel.frame = .zero
        }

        let statsSize = statsLabel.sizeThatFits(CGSize(width: 120, height: h))
        let statsW = ceil(statsSize.width)
        if statsW > 0 {
            statsLabel.frame = CGRect(x: trailingX - statsW, y: (h - ceil(statsSize.height)) / 2, width: statsW, height: ceil(statsSize.height))
            trailingX -= statsW + 8
        } else {
            statsLabel.frame = .zero
        }

        let chevronX: CGFloat = 12
        let chevronW: CGFloat = 13
        chevronView.frame = CGRect(x: chevronX, y: (h - 14) / 2, width: chevronW, height: 14)

        let textX = chevronX + chevronW + 8
        let textW = max(20, trailingX - textX)
        let titleH = ceil(fileNameLabel.font.lineHeight)
        if hasDirectory {
            let dirH = ceil(directoryLabel.font.lineHeight)
            let totalH = titleH + 1 + dirH
            let topY = (h - totalH) / 2
            fileNameLabel.frame = CGRect(x: textX, y: topY, width: textW, height: titleH)
            directoryLabel.frame = CGRect(x: textX, y: topY + titleH + 1, width: textW, height: dirH)
        } else {
            fileNameLabel.frame = CGRect(x: textX, y: (h - titleH) / 2, width: textW, height: titleH)
            directoryLabel.frame = .zero
        }

        toggleButton.frame = CGRect(x: 0, y: 0, width: showsCommentButton ? commentButton.frame.minX : w, height: h)
    }

    @objc private func didTapToggle() {
        onToggleCollapse?()
    }

    @objc private func didTapComment() {
        onCommentFile?()
    }
}

// MARK: - Code Line Cell (Recycled, Pinned Gutter, Direct Frame Layout)

private final class CodeLineCell: UITableViewCell {
    static let reuseId = "CodeLineCell"
    private static let windowThresholdColumns = 240
    private static let maxSingleLabelWidth: CGFloat = 2400
    private static let codeVerticalPad: CGFloat = 3
    private static let codeLeadingPad: CGFloat = 6
    private static let codeTrailingPad: CGFloat = 10

    private let gutterContainer = UIView()
    private let lineNumberLabel = UILabel()
    private let prefixLabel = UILabel()
    private let gutterShadowLine = UIView()
    private let codeClipView = UIView()
    private let codeLabel = UILabel()

    private(set) var sectionIndex: Int = 0
    private var gutterWidth: CGFloat = 48
    private var showsDiffPrefix: Bool = true
    private var wrapLines: Bool = true
    private var horizontalOffset: CGFloat = 0
    private var charWidth: CGFloat = 7.2
    private var unwrappedLineWidth: CGFloat = 0

    // Substring windowing state for very wide (> 240 col) ASCII lines in unwrapped mode.
    private var windowedFullText: String?
    private var windowedTotalCols: Int = 0
    private var lastWindowStart: Int = -1
    private var lastWindowEnd: Int = -1

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)

        backgroundColor = .secondarySystemGroupedBackground
        contentView.backgroundColor = .clear

        let selectedBg = UIView()
        selectedBg.backgroundColor = UIColor.tintColor.withAlphaComponent(0.18)
        selectedBackgroundView = selectedBg

        gutterContainer.backgroundColor = .clear
        contentView.addSubview(gutterContainer)

        lineNumberLabel.textAlignment = .right
        lineNumberLabel.numberOfLines = 1
        gutterContainer.addSubview(lineNumberLabel)

        prefixLabel.textAlignment = .center
        prefixLabel.numberOfLines = 1
        gutterContainer.addSubview(prefixLabel)

        gutterShadowLine.backgroundColor = .separator
        gutterShadowLine.isHidden = true
        gutterContainer.addSubview(gutterShadowLine)

        codeClipView.backgroundColor = .clear
        codeClipView.clipsToBounds = true
        contentView.addSubview(codeClipView)

        codeLabel.textColor = .label
        codeLabel.lineBreakStrategy = []
        codeClipView.addSubview(codeLabel)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(
        item: CodeLineItem,
        sectionIndex: Int,
        gutterWidth: CGFloat,
        showsDiffPrefix: Bool,
        wrapLines: Bool,
        horizontalOffset: CGFloat,
        canReview: Bool,
        codeFont: UIFont,
        lineNumFont: UIFont,
        prefixFont: UIFont,
        charWidth: CGFloat
    ) {
        self.sectionIndex = sectionIndex
        self.gutterWidth = gutterWidth
        self.showsDiffPrefix = showsDiffPrefix
        self.wrapLines = wrapLines
        self.horizontalOffset = horizontalOffset
        self.charWidth = charWidth

        selectionStyle = canReview ? .default : .none

        switch item.kind {
        case .added:
            contentView.backgroundColor = UIColor.systemGreen.withAlphaComponent(0.14)
            prefixLabel.text = "+"
            prefixLabel.textColor = .systemGreen
        case .removed:
            contentView.backgroundColor = UIColor.systemRed.withAlphaComponent(0.14)
            prefixLabel.text = "−"
            prefixLabel.textColor = .systemRed
        case .context:
            contentView.backgroundColor = .clear
            prefixLabel.text = " "
            prefixLabel.textColor = .secondaryLabel
        case .plain:
            contentView.backgroundColor = .clear
            prefixLabel.text = nil
        }

        prefixLabel.font = prefixFont
        prefixLabel.isHidden = !showsDiffPrefix

        lineNumberLabel.font = lineNumFont
        lineNumberLabel.text = item.lineNumberText
        lineNumberLabel.textColor = item.hasComments ? .tintColor : .tertiaryLabel

        codeLabel.font = codeFont

        if wrapLines {
            windowedFullText = nil
            windowedTotalCols = 0
            lastWindowStart = -1
            lastWindowEnd = -1
            codeLabel.numberOfLines = 0
            codeLabel.lineBreakMode = .byWordWrapping
            codeLabel.text = item.displayText.isEmpty ? " " : item.displayText
        } else {
            codeLabel.numberOfLines = 1
            if item.isASCII && item.columnCount > Self.windowThresholdColumns {
                windowedFullText = item.displayText
                windowedTotalCols = item.columnCount
                lastWindowStart = -1
                lastWindowEnd = -1
                codeLabel.lineBreakMode = .byClipping
            } else {
                windowedFullText = nil
                windowedTotalCols = 0
                lastWindowStart = -1
                lastWindowEnd = -1
                let pixelW: CGFloat
                if item.isASCII {
                    pixelW = ceil(CGFloat(item.columnCount) * charWidth) + 16
                } else {
                    pixelW = ceil((item.displayText as NSString).size(withAttributes: [.font: codeFont]).width) + 16
                }
                unwrappedLineWidth = min(Self.maxSingleLabelWidth, pixelW)
                codeLabel.lineBreakMode = pixelW > Self.maxSingleLabelWidth ? .byTruncatingTail : .byClipping
                codeLabel.text = item.displayText.isEmpty ? " " : item.displayText
            }
        }

        gutterShadowLine.isHidden = wrapLines || horizontalOffset <= 0.5

        let kindLabel: String
        switch item.kind {
        case .added: kindLabel = "Added"
        case .removed: kindLabel = "Removed"
        case .context, .plain: kindLabel = ""
        }
        let prefixAcc = kindLabel.isEmpty ? "" : "\(kindLabel), "
        if item.lineNumberText.isEmpty {
            accessibilityLabel = "\(prefixAcc)\(item.displayText)"
        } else {
            accessibilityLabel = "Line \(item.lineNumberText), \(prefixAcc)\(item.displayText)"
        }
        accessibilityHint = canReview ? "Tap to add a review comment" : nil

        setNeedsLayout()
    }

    func applyHorizontalOffset(_ offset: CGFloat) {
        guard !wrapLines else { return }
        horizontalOffset = offset
        gutterShadowLine.isHidden = offset <= 0.5
        layoutCodeLabelUnwrapped()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let w = contentView.bounds.width
        let h = contentView.bounds.height
        let pixel: CGFloat = 1.0 / max(1, traitCollection.displayScale)

        gutterContainer.frame = CGRect(x: 0, y: 0, width: gutterWidth, height: h)
        gutterShadowLine.frame = CGRect(x: gutterWidth - pixel, y: 0, width: pixel, height: h)

        let lineNumH = ceil(lineNumberLabel.font.lineHeight)
        let topY = Self.codeVerticalPad + max(0, (ceil(codeLabel.font.lineHeight) - lineNumH) / 2)

        if showsDiffPrefix {
            let prefixW: CGFloat = 14
            let numW = max(16, gutterWidth - prefixW - 10)
            lineNumberLabel.frame = CGRect(x: 6, y: topY, width: numW, height: lineNumH)
            prefixLabel.frame = CGRect(x: gutterWidth - prefixW - 2, y: Self.codeVerticalPad, width: prefixW, height: ceil(prefixLabel.font.lineHeight))
        } else {
            let numW = max(16, gutterWidth - 14)
            lineNumberLabel.frame = CGRect(x: 8, y: topY, width: numW, height: lineNumH)
            prefixLabel.frame = .zero
        }

        codeClipView.frame = CGRect(x: gutterWidth, y: 0, width: max(0, w - gutterWidth), height: h)

        if wrapLines {
            let textW = max(0, codeClipView.bounds.width - Self.codeLeadingPad - Self.codeTrailingPad)
            codeLabel.frame = CGRect(
                x: Self.codeLeadingPad,
                y: Self.codeVerticalPad,
                width: textW,
                height: max(0, h - Self.codeVerticalPad * 2)
            )
        } else {
            layoutCodeLabelUnwrapped()
        }
    }

    private func layoutCodeLabelUnwrapped() {
        let h = contentView.bounds.height
        let contentH = max(0, h - Self.codeVerticalPad * 2)
        let clipW = codeClipView.bounds.width

        if let fullText = windowedFullText {
            let startCol = max(0, Int(floor(horizontalOffset / charWidth)) - 4)
            let visibleCols = Int(ceil(clipW / charWidth)) + 12
            let endCol = min(windowedTotalCols, startCol + visibleCols)
            if startCol != lastWindowStart || endCol != lastWindowEnd {
                lastWindowStart = startCol
                lastWindowEnd = endCol
                if startCol < endCol {
                    let utf8 = fullText.utf8
                    let s = utf8.index(utf8.startIndex, offsetBy: startCol)
                    let e = utf8.index(utf8.startIndex, offsetBy: endCol)
                    codeLabel.text = String(decoding: utf8[s..<e], as: UTF8.self)
                } else {
                    codeLabel.text = " "
                }
            }
            let sliceW = CGFloat(max(0, endCol - startCol)) * charWidth + 24
            codeLabel.frame = CGRect(
                x: Self.codeLeadingPad + CGFloat(startCol) * charWidth - horizontalOffset,
                y: Self.codeVerticalPad,
                width: sliceW,
                height: contentH
            )
        } else {
            let labelW = max(clipW - Self.codeLeadingPad, unwrappedLineWidth)
            codeLabel.frame = CGRect(
                x: Self.codeLeadingPad - horizontalOffset,
                y: Self.codeVerticalPad,
                width: labelW,
                height: contentH
            )
        }
    }
}

// MARK: - Hunk Header Cell

private final class CodeHunkCell: UITableViewCell {
    static let reuseId = "CodeHunkCell"

    private let label = UILabel()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .secondarySystemGroupedBackground
        contentView.backgroundColor = UIColor.systemBlue.withAlphaComponent(0.10)

        label.textColor = .secondaryLabel
        label.numberOfLines = 1
        label.lineBreakMode = .byTruncatingTail
        contentView.addSubview(label)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(text: String, font: UIFont) {
        label.font = font
        label.text = text
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        label.frame = contentView.bounds.inset(by: UIEdgeInsets(top: 4, left: 12, bottom: 4, right: 12))
    }
}

// MARK: - Notice Cell (Binary / Empty / Truncated)

private final class CodeNoticeCell: UITableViewCell {
    static let reuseId = "CodeNoticeCell"

    private let label = UILabel()

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .secondarySystemGroupedBackground
        contentView.backgroundColor = .clear

        label.textColor = .secondaryLabel
        label.numberOfLines = 1
        label.lineBreakMode = .byTruncatingTail
        contentView.addSubview(label)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func configure(text: String, font: UIFont) {
        label.font = font
        label.text = text
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        label.frame = contentView.bounds.inset(by: UIEdgeInsets(top: 6, left: 14, bottom: 6, right: 14))
    }
}

// MARK: - Inline Review Comment Cell

private final class CodeReviewCommentCell: UITableViewCell {
    static let reuseId = "CodeReviewCommentCell"

    private static let outerHPad: CGFloat = 10
    private static let outerVPad: CGFloat = 5
    private static let cardHPad: CGFloat = 10
    private static let cardVPad: CGFloat = 8
    private static let iconWidth: CGFloat = 14
    private static let iconSpacing: CGFloat = 8
    private static let removeWidth: CGFloat = 24
    private static let removeSpacing: CGFloat = 6

    private let cardView = UIView()
    private let iconView = UIImageView()
    private let noteLabel = UILabel()
    private let statusLabel = UILabel()
    private let removeButton = UIButton(type: .system)

    private var showsStatus = false
    private var showsRemove = false
    private var onRemove: (() -> Void)?

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        selectionStyle = .none
        backgroundColor = .secondarySystemGroupedBackground
        contentView.backgroundColor = .clear

        cardView.backgroundColor = UIColor.tintColor.withAlphaComponent(0.13)
        cardView.layer.cornerRadius = 10
        cardView.layer.cornerCurve = .continuous
        contentView.addSubview(cardView)

        let iconConfig = UIImage.SymbolConfiguration(pointSize: 12, weight: .regular)
        iconView.image = UIImage(systemName: "text.bubble.fill", withConfiguration: iconConfig)
        iconView.tintColor = .tintColor
        iconView.contentMode = .scaleAspectFit
        cardView.addSubview(iconView)

        noteLabel.textColor = .label
        noteLabel.numberOfLines = 0
        noteLabel.lineBreakMode = .byWordWrapping
        noteLabel.lineBreakStrategy = []
        cardView.addSubview(noteLabel)

        statusLabel.text = "Sending…"
        statusLabel.textColor = .secondaryLabel
        statusLabel.numberOfLines = 1
        cardView.addSubview(statusLabel)

        let xConfig = UIImage.SymbolConfiguration(pointSize: 11, weight: .semibold)
        removeButton.setImage(UIImage(systemName: "xmark", withConfiguration: xConfig), for: .normal)
        removeButton.tintColor = .secondaryLabel
        removeButton.accessibilityLabel = "Remove comment"
        removeButton.addTarget(self, action: #selector(didTapRemove), for: .touchUpInside)
        cardView.addSubview(removeButton)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func preferredHeight(
        for pin: ReviewPinModel,
        width: CGFloat,
        noteFont: UIFont,
        statusFont: UIFont
    ) -> CGFloat {
        let cardW = max(80, width - outerHPad * 2)
        let trailingSpace: CGFloat = pin.status == .queued ? (removeWidth + removeSpacing) : 0
        let textW = max(40, cardW - cardHPad * 2 - iconWidth - iconSpacing - trailingSpace)
        let para = NSMutableParagraphStyle()
        para.lineBreakMode = .byWordWrapping
        para.lineBreakStrategy = []
        let rect = (pin.note as NSString).boundingRect(
            with: CGSize(width: textW, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: noteFont, .paragraphStyle: para],
            context: nil
        )
        var textH = ceil(rect.height) + 1
        if pin.status == .applying {
            textH += 2 + ceil(statusFont.lineHeight)
        }
        let cardH = max(34, textH + cardVPad * 2)
        return cardH + outerVPad * 2
    }

    func configure(
        pin: ReviewPinModel,
        noteFont: UIFont,
        statusFont: UIFont,
        onRemove: @escaping () -> Void
    ) {
        self.onRemove = onRemove
        self.showsStatus = pin.status == .applying
        self.showsRemove = pin.status == .queued

        noteLabel.font = noteFont
        noteLabel.text = pin.note
        statusLabel.font = statusFont
        statusLabel.isHidden = !showsStatus
        removeButton.isHidden = !showsRemove
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let w = contentView.bounds.width
        let h = contentView.bounds.height
        cardView.frame = CGRect(
            x: Self.outerHPad,
            y: Self.outerVPad,
            width: max(0, w - Self.outerHPad * 2),
            height: max(0, h - Self.outerVPad * 2)
        )
        let cw = cardView.bounds.width
        let ch = cardView.bounds.height

        iconView.frame = CGRect(x: Self.cardHPad, y: Self.cardVPad + 2, width: Self.iconWidth, height: 14)

        let trailingSpace: CGFloat
        if showsRemove {
            removeButton.frame = CGRect(
                x: cw - Self.cardHPad - Self.removeWidth,
                y: Self.cardVPad - 2,
                width: Self.removeWidth,
                height: 24
            )
            trailingSpace = Self.removeWidth + Self.removeSpacing
        } else {
            removeButton.frame = .zero
            trailingSpace = 0
        }

        let textX = Self.cardHPad + Self.iconWidth + Self.iconSpacing
        let textW = max(20, cw - textX - Self.cardHPad - trailingSpace)
        let statusH: CGFloat = showsStatus ? ceil(statusLabel.font.lineHeight) : 0
        let noteH = max(0, ch - Self.cardVPad * 2 - (showsStatus ? statusH + 2 : 0))
        noteLabel.frame = CGRect(x: textX, y: Self.cardVPad, width: textW, height: noteH)
        if showsStatus {
            statusLabel.frame = CGRect(x: textX, y: noteLabel.frame.maxY + 2, width: textW, height: statusH)
        } else {
            statusLabel.frame = .zero
        }
    }

    @objc private func didTapRemove() {
        onRemove?()
    }
}
