import SwiftUI

/// An agent reply rendered as Markdown: headings, paragraphs, lists, code
/// blocks, quotes, rules and tables, with inline emphasis, code and links.
/// `streaming` tolerates a reply that is still arriving (an open code fence,
/// an unclosed `**`). Links open only for http, https and mailto.
///
/// A finished reply's tables and sections each have a Copy button (above the
/// table, beside the heading) that copies them as Markdown.
///
/// `own` is for a message you sent: the line breaks you typed are kept,
/// a `<tag>` outside code still shows, the view is only as wide as its
/// words (it sits in a bubble), and there is nothing to copy but code.
struct MarkdownView: View, Equatable {
    let text: String
    var streaming = false
    var own = false

    nonisolated static func == (lhs: MarkdownView, rhs: MarkdownView) -> Bool {
        lhs.text == rhs.text && lhs.streaming == rhs.streaming && lhs.own == rhs.own
    }

    private var document: MarkdownDocument {
        if own {
            return MarkdownDocument(blocks: MarkdownParser.parse(MarkdownParser.keepTags(text), hardBreaks: true))
        }
        return MarkdownParser.document(text, streaming: streaming)
    }

    var body: some View {
        let doc = document
        MarkdownBlocksView(blocks: doc.blocks, depth: 0, sections: doc.sections)
            .frame(maxWidth: own ? nil : .infinity, alignment: .leading)
            .textSelection(.enabled)
            .environment(\.markdownCopyable, !own && !streaming)
            .environment(\.openURL, OpenURLAction { url in
                MarkdownParser.isAllowedLink(url) ? .systemAction : .discarded
            })
    }
}

/// Whether tables (at any depth) show their Copy button: in a finished reply.
private struct MarkdownCopyableKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    var markdownCopyable: Bool {
        get { self[MarkdownCopyableKey.self] }
        set { self[MarkdownCopyableKey.self] = newValue }
    }
}

/// A sequence of blocks, stacked. `depth` is the list nesting level.
/// `sections`: the Markdown of the section each heading among them starts,
/// by the heading's index (the top level of a reply only).
struct MarkdownBlocksView: View {
    let blocks: [MarkdownBlock]
    let depth: Int
    var sections: [Int: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(blocks.indices, id: \.self) { i in
                MarkdownBlockView(block: blocks[i], depth: depth, section: sections[i])
            }
        }
    }
}

/// Copies a table or a section as Markdown; a checkmark and "Copied" for a
/// moment after. As a code block's Copy button.
struct MarkdownCopyButton: View {
    let text: String
    /// "Copy Table as Markdown".
    let label: String

    @State private var copies = 0
    @State private var copied = false

    var body: some View {
        Button {
            UIPasteboard.general.string = text
            copies += 1
        } label: {
            if copied {
                Label("Copied", systemImage: "checkmark")
                    .labelStyle(.titleAndIcon)
                    .font(.caption)
                    .padding(.horizontal, 10)
            } else {
                Image(systemName: "doc.on.doc")
                    .font(.footnote)
                    .frame(width: 44)
            }
        }
        .buttonStyle(.borderless)
        .foregroundStyle(.secondary)
        .frame(height: 30)
        .contentShape(Rectangle())
        .accessibilityLabel(copied ? "Copied" : label)
        .sensoryFeedback(.success, trigger: copies)
        .task(id: copies) {
            guard copies > 0 else { return }
            copied = true
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { copied = false }
        }
    }
}

struct MarkdownBlockView: View {
    let block: MarkdownBlock
    let depth: Int
    /// For a heading: its section as Markdown, to copy.
    var section: String? = nil

    var body: some View {
        switch block {
        case let .heading(level, text):
            MarkdownHeading(level: level, text: text, section: section)
        case let .paragraph(text):
            InlineMarkdownText(source: text)
        case let .code(language, code, closed):
            // Not while the fence is still arriving: half a command is no
            // use on the clipboard.
            CodeBlock(text: code, language: language, font: .footnote.monospaced(), copyable: closed)
        case let .quote(inner):
            MarkdownQuote(blocks: inner, depth: depth)
        case let .list(list):
            MarkdownListView(list: list, depth: depth)
        case let .table(table):
            MarkdownTableView(table: table)
        case .rule:
            Divider()
                .padding(.vertical, 4)
        }
    }
}

/// Inline Markdown (emphasis, strikethrough, code spans, links) as one
/// `Text`; plain text if it does not parse.
struct InlineMarkdownText: View {
    let source: String

    var body: some View {
        Text(InlineMarkdownText.attributed(source))
            .fixedSize(horizontal: false, vertical: true)
    }

    static func attributed(_ source: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        guard var out = try? AttributedString(markdown: source, options: options) else {
            return AttributedString(source)
        }
        // Code spans get a faint background, as on the desktop.
        var codeRanges: [Range<AttributedString.Index>] = []
        for run in out.runs {
            if let intent = run.inlinePresentationIntent, intent.contains(.code) {
                codeRanges.append(run.range)
            }
        }
        for range in codeRanges {
            out[range].backgroundColor = Color(uiColor: .tertiarySystemFill)
        }
        return out
    }
}

struct MarkdownHeading: View {
    let level: Int
    let text: String
    /// Its section as Markdown: a Copy button for it at the trailing edge,
    /// in a finished reply.
    var section: String? = nil

    @Environment(\.markdownCopyable) private var copyable

    var body: some View {
        if let section, copyable {
            HStack(alignment: .center, spacing: 4) {
                title
                Spacer(minLength: 0)
                MarkdownCopyButton(text: section, label: "Copy Section as Markdown")
            }
        } else {
            title
        }
    }

    private var title: some View {
        InlineMarkdownText(source: text)
            .font(headingFont)
            .padding(.top, level <= 2 ? 4 : 0)
            .accessibilityAddTraits(.isHeader)
    }

    private var headingFont: Font {
        switch level {
        case 1: return .title2.bold()
        case 2: return .title3.bold()
        case 3: return .headline
        default: return .subheadline.bold()
        }
    }
}

struct MarkdownQuote: View {
    let blocks: [MarkdownBlock]
    let depth: Int

    var body: some View {
        MarkdownBlocksView(blocks: blocks, depth: depth)
            .foregroundStyle(.secondary)
            .padding(.leading, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .leading) {
                RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                    .fill(Color(uiColor: .tertiaryLabel))
                    .frame(width: 3)
            }
    }
}

struct MarkdownListView: View {
    let list: MarkdownList
    let depth: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(list.items.indices, id: \.self) { i in
                MarkdownListItemView(item: list.items[i], marker: marker(i), depth: depth)
            }
        }
    }

    private func marker(_ i: Int) -> String {
        if list.ordered { return "\(list.start + i)." }
        switch depth % 3 {
        case 0: return "\u{2022}"   // •
        case 1: return "\u{25E6}"   // ◦
        default: return "\u{25AA}"  // ▪
        }
    }
}

struct MarkdownListItemView: View {
    let item: MarkdownListItem
    let marker: String
    let depth: Int

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            markerView
            MarkdownBlocksView(blocks: item.blocks, depth: depth + 1)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private var markerView: some View {
        if let done = item.task {
            Image(systemName: done ? "checkmark.square.fill" : "square")
                .foregroundStyle(done ? Color.accentColor : Color.secondary)
        } else {
            Text(marker)
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
    }
}

/// A simple grid that scrolls sideways when it is wider than the screen.
/// While it is, the edge with more of it past it fades out and a thin track
/// under it, always shown, says how much is out of sight and where.
struct MarkdownTableView: View {
    let table: MarkdownTable

    @Environment(\.markdownCopyable) private var copyable

    /// The viewport's width, the grid's, and how far the grid has scrolled.
    @State private var viewport: CGFloat = 0
    @State private var content: CGFloat = 0
    @State private var offset: CGFloat = 0
    /// The scroll view's own space: the grid's `minX` in it is how far it's scrolled.
    private let space = "markdown-table"

    private var overflow: CGFloat { max(content - viewport, 0) }
    private var overflows: Bool { overflow > 1 }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if copyable {
                // Over the table's trailing corner (or the viewport's, for a
                // table wider than it), so it never covers a cell.
                HStack(spacing: 0) {
                    Spacer(minLength: 0)
                    MarkdownCopyButton(text: table.markdown, label: "Copy Table as Markdown")
                }
                .frame(maxWidth: content > 0 ? content : .infinity)
                .padding(.bottom, -6)
            }
            ScrollView(.horizontal) {
                grid
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(space)) } action: { r in
                        content = r.width
                        offset = -r.minX
                    }
            }
            // The track below stands in for the indicator, which only
            // shows mid-scroll.
            .scrollIndicators(.hidden)
            .coordinateSpace(.named(space))
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { viewport = $0 }
            .mask { fadeMask }
            if overflows {
                track
            }
        }
    }

    private var grid: some View {
        Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
            GridRow {
                ForEach(table.header.indices, id: \.self) { c in
                    MarkdownTableCell(text: table.header[c], header: true)
                        .gridColumnAlignment(alignment(c))
                }
            }
            ForEach(table.rows.indices, id: \.self) { r in
                Divider()
                    .gridCellUnsizedAxes(.horizontal)
                GridRow {
                    ForEach(table.rows[r].indices, id: \.self) { c in
                        MarkdownTableCell(text: table.rows[r][c], header: false)
                    }
                }
            }
        }
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color(uiColor: .separator), lineWidth: 0.5)
        )
    }

    /// Opaque where the grid shows, fading out over the edge it continues
    /// past: the trailing one at first, the leading one once scrolled.
    private var fadeMask: some View {
        let leading = overflows && offset > 1
        let trailing = overflows && offset < overflow - 1
        return HStack(spacing: 0) {
            LinearGradient(colors: [.black.opacity(leading ? 0 : 1), .black], startPoint: .leading, endPoint: .trailing)
                .frame(width: 28)
            Rectangle()
            LinearGradient(colors: [.black, .black.opacity(trailing ? 0 : 1)], startPoint: .leading, endPoint: .trailing)
                .frame(width: 28)
        }
    }

    /// The share of the grid in view, at where it is in the grid.
    private var track: some View {
        let thumb = max(viewport * viewport / max(content, 1), 24)
        let progress = min(max(offset / max(overflow, 1), 0), 1)
        return Capsule()
            .fill(Color(uiColor: .tertiarySystemFill))
            .frame(height: 3)
            .overlay(alignment: .leading) {
                Capsule()
                    .fill(Color(uiColor: .tertiaryLabel))
                    .frame(width: thumb, height: 3)
                    .offset(x: (viewport - thumb) * progress)
            }
            .accessibilityHidden(true)
    }

    private func alignment(_ c: Int) -> HorizontalAlignment {
        guard c < table.alignments.count else { return .leading }
        switch table.alignments[c] {
        case .center: return .center
        case .right: return .trailing
        case .left, .none: return .leading
        }
    }
}

struct MarkdownTableCell: View {
    let text: String
    let header: Bool

    var body: some View {
        InlineMarkdownText(source: text)
            .font(header ? Font.subheadline.weight(.semibold) : Font.subheadline)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
    }
}
