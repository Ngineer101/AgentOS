import SwiftUI
import UIKit

/// Context passed through SwiftUI environment so headings, tables, code blocks,
/// diagrams, and rich cards can pin/unpin individual sections or blocks to the
/// session with a single tap on mobile.
struct MarkdownPinContext: Equatable {
    let sessionId: String
    let eventSeq: Int64
    let pinnedAnchors: Set<String>
    let onTogglePin: (String, String, String) -> Void

    static func == (lhs: MarkdownPinContext, rhs: MarkdownPinContext) -> Bool {
        lhs.sessionId == rhs.sessionId
            && lhs.eventSeq == rhs.eventSeq
            && lhs.pinnedAnchors == rhs.pinnedAnchors
    }
}

private struct MarkdownPinContextKey: EnvironmentKey {
    static let defaultValue: MarkdownPinContext? = nil
}

private struct MarkdownQuickReplyKey: EnvironmentKey {
    static let defaultValue: ((String) -> Void)? = nil
}

extension EnvironmentValues {
    var markdownPinContext: MarkdownPinContext? {
        get { self[MarkdownPinContextKey.self] }
        set { self[MarkdownPinContextKey.self] = newValue }
    }

    var markdownQuickReply: ((String) -> Void)? {
        get { self[MarkdownQuickReplyKey.self] }
        set { self[MarkdownQuickReplyKey.self] = newValue }
    }
}

/// An agent reply rendered as Markdown: headings, paragraphs, lists (with
/// tappable task checkboxes), code blocks, quotes, callout boxes, collapsible
/// `<details>`, interactive step checklists, quick-reply chips, key-value
/// summaries, option comparison cards, native Mermaid diagrams, rules and tables.
struct MarkdownView: View, Equatable {
    let text: String
    var streaming = false
    var own = false
    /// Anchors pinned inside this message (`section:N`, `table:N`, `fence:N`),
    /// tracked here so `.equatable()` re-renders immediately when a pin toggles.
    var pinnedAnchors: Set<String> = []

    nonisolated static func == (lhs: MarkdownView, rhs: MarkdownView) -> Bool {
        lhs.text == rhs.text
            && lhs.streaming == rhs.streaming
            && lhs.own == rhs.own
            && lhs.pinnedAnchors == rhs.pinnedAnchors
    }

    private var document: MarkdownDocument {
        if own {
            return MarkdownDocument(blocks: MarkdownParser.parse(MarkdownParser.keepTags(text), hardBreaks: true))
        }
        return MarkdownParser.document(text, streaming: streaming)
    }

    var body: some View {
        let doc = document
        MarkdownBlocksView(
            blocks: doc.blocks,
            depth: 0,
            sections: doc.sections,
            sectionOrdinals: doc.sectionOrdinals,
            tableOrdinals: doc.tableOrdinals,
            fenceOrdinals: doc.fenceOrdinals
        )
        .frame(maxWidth: own ? nil : .infinity, alignment: .leading)
        .textSelection(.enabled)
        .environment(\.markdownCopyable, !own && !streaming)
        .environment(\.openURL, OpenURLAction { url in
            MarkdownParser.isAllowedLink(url) ? .systemAction : .discarded
        })
    }
}

/// Whether tables, sections, and rich blocks show their Copy / Pin controls.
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
struct MarkdownBlocksView: View {
    let blocks: [MarkdownBlock]
    let depth: Int
    var sections: [Int: String] = [:]
    var sectionOrdinals: [Int: Int] = [:]
    var tableOrdinals: [Int: Int] = [:]
    var fenceOrdinals: [Int: Int] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(blocks.indices, id: \.self) { i in
                MarkdownBlockView(
                    block: blocks[i],
                    depth: depth,
                    section: sections[i],
                    sectionOrdinal: sectionOrdinals[i],
                    tableOrdinal: tableOrdinals[i],
                    fenceOrdinal: fenceOrdinals[i]
                )
            }
        }
    }
}

/// Copies a table, section, or rich block as Markdown; a checkmark and "Copied"
/// for a moment after.
struct MarkdownCopyButton: View {
    let text: String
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
                    .padding(.horizontal, 8)
            } else {
                Image(systemName: "doc.on.doc")
                    .font(.footnote)
                    .frame(width: 34)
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

/// Pins or unpins an individual section or block (`section:N`, `table:N`, `fence:N`).
struct MarkdownPinButton: View {
    let anchor: String
    let title: String
    let excerpt: String
    let context: MarkdownPinContext

    @State private var taps = 0

    private var isPinned: Bool {
        context.pinnedAnchors.contains(anchor)
    }

    var body: some View {
        Button {
            taps += 1
            context.onTogglePin(anchor, title, excerpt)
        } label: {
            Image(systemName: isPinned ? "pin.fill" : "pin")
                .font(.footnote)
                .foregroundStyle(isPinned ? Color.accentColor : Color.secondary)
                .frame(width: 34, height: 30)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(isPinned ? "Unpin \(title)" : "Pin \(title)")
        .sensoryFeedback(.impact(flexibility: .soft), trigger: taps)
    }
}

struct MarkdownBlockView: View {
    let block: MarkdownBlock
    let depth: Int
    var section: String? = nil
    var sectionOrdinal: Int? = nil
    var tableOrdinal: Int? = nil
    var fenceOrdinal: Int? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext

    var body: some View {
        switch block {
        case let .heading(level, text):
            MarkdownHeading(
                level: level,
                text: text,
                section: section,
                anchor: sectionOrdinal.map { "section:\($0)" }
            )
        case let .paragraph(text):
            InlineMarkdownText(source: text)
        case let .code(language, code, closed):
            VStack(alignment: .trailing, spacing: 4) {
                if closed, copyable, let pinContext, let ord = fenceOrdinal {
                    let lang = language ?? ""
                    let title = lang.isEmpty ? "Code block" : "Code (\(lang))"
                    HStack(spacing: 0) {
                        Spacer(minLength: 0)
                        MarkdownPinButton(
                            anchor: "fence:\(ord)",
                            title: title,
                            excerpt: "```\(lang)\n\(code)\n```",
                            context: pinContext
                        )
                    }
                    .padding(.bottom, -6)
                }
                CodeBlock(text: code, language: language, font: .footnote.monospaced(), copyable: closed)
            }
        case let .quote(inner):
            MarkdownQuote(blocks: inner, depth: depth)
        case let .callout(kind, inner):
            MarkdownCalloutView(kind: kind, blocks: inner, depth: depth)
        case let .details(summary, inner, defaultOpen):
            MarkdownDetailsView(summary: summary, blocks: inner, depth: depth, defaultOpen: defaultOpen)
        case let .steps(title, items, raw, closed):
            MarkdownStepsCard(
                title: title ?? "Steps",
                items: items,
                raw: raw,
                closed: closed,
                anchor: fenceOrdinal.map { "fence:\($0)" }
            )
        case let .chips(chips, closed):
            if closed && !chips.isEmpty {
                MarkdownQuickChipsRow(chips: chips)
            }
        case let .summary(title, rows, raw, closed):
            MarkdownSummaryCard(
                title: title ?? "Summary",
                rows: rows,
                raw: raw,
                closed: closed,
                anchor: fenceOrdinal.map { "fence:\($0)" }
            )
        case let .compare(options, raw, closed):
            MarkdownCompareCards(
                options: options,
                raw: raw,
                closed: closed,
                anchor: fenceOrdinal.map { "fence:\($0)" }
            )
        case let .mermaid(source, closed):
            MermaidBlockView(
                source: source,
                closed: closed,
                anchor: fenceOrdinal.map { "fence:\($0)" }
            )
        case let .list(list):
            MarkdownListView(list: list, depth: depth)
        case let .table(table):
            MarkdownTableView(table: table, anchor: tableOrdinal.map { "table:\($0)" })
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
    var section: String? = nil
    var anchor: String? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext

    private var cleanTitle: String {
        text.replacingOccurrences(of: "**", with: "")
            .replacingOccurrences(of: "`", with: "")
            .trimmingCharacters(in: .whitespaces)
    }

    var body: some View {
        if let section, copyable {
            HStack(alignment: .center, spacing: 2) {
                title
                Spacer(minLength: 0)
                if let pinContext, let anchor {
                    MarkdownPinButton(
                        anchor: anchor,
                        title: cleanTitle.isEmpty ? "Pinned section" : cleanTitle,
                        excerpt: section,
                        context: pinContext
                    )
                }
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

// MARK: - Rich Blocks (Callout, Details, Steps, Chips, Summary, Compare)

struct MarkdownCalloutView: View {
    let kind: MarkdownCalloutKind
    let blocks: [MarkdownBlock]
    let depth: Int

    private var tint: Color {
        switch kind {
        case .note: return .blue
        case .tip: return Palette.green
        case .important: return .purple
        case .warning: return Palette.orange
        case .caution: return Palette.red
        }
    }

    private var iconName: String {
        switch kind {
        case .note: return "info.circle.fill"
        case .tip: return "lightbulb.fill"
        case .important: return "exclamationmark.bubble.fill"
        case .warning: return "exclamationmark.triangle.fill"
        case .caution: return "flame.fill"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(kind.title, systemImage: iconName)
                .font(.caption.weight(.semibold))
                .foregroundStyle(tint)
            MarkdownBlocksView(blocks: blocks, depth: depth)
                .font(.subheadline)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.10), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(alignment: .leading) {
            RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                .fill(tint)
                .frame(width: 3)
                .padding(.vertical, 8)
                .padding(.leading, 3)
        }
    }
}

struct MarkdownDetailsView: View {
    let summary: String
    let blocks: [MarkdownBlock]
    let depth: Int
    @State private var expanded: Bool

    init(summary: String, blocks: [MarkdownBlock], depth: Int, defaultOpen: Bool) {
        self.summary = summary
        self.blocks = blocks
        self.depth = depth
        _expanded = State(initialValue: defaultOpen)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                withAnimation(.snappy(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                    Text(summary)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.primary)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if expanded {
                Divider()
                MarkdownBlocksView(blocks: blocks, depth: depth)
                    .font(.subheadline)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Color.white.opacity(0.08), lineWidth: 0.5)
        )
    }
}

/// Interactive checkable steps card (local-only state per user preference).
struct MarkdownStepsCard: View {
    let title: String
    let items: [MarkdownStepItem]
    let raw: String
    let closed: Bool
    var anchor: String? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext
    @State private var overrides: [Int: Bool] = [:]
    @State private var toggleCount = 0

    private func isChecked(_ i: Int) -> Bool {
        overrides[i] ?? items[i].defaultDone
    }

    private var doneCount: Int {
        items.indices.filter { isChecked($0) }.count
    }

    var body: some View {
        let total = items.count
        let allDone = total > 0 && doneCount == total
        let progress = total > 0 ? CGFloat(doneCount) / CGFloat(total) : 0

        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: allDone ? "checkmark.circle.fill" : "checklist")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(allDone ? Palette.green : Color.accentColor)
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                Spacer(minLength: 4)
                Text("\(doneCount)/\(total)")
                    .font(.caption2.monospacedDigit().weight(.semibold))
                    .foregroundStyle(allDone ? Palette.green : .secondary)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(
                        allDone ? Palette.green.opacity(0.16) : Color(uiColor: .tertiarySystemFill),
                        in: Capsule()
                    )
                if closed && copyable {
                    if let pinContext, let anchor {
                        MarkdownPinButton(anchor: anchor, title: title, excerpt: raw, context: pinContext)
                    }
                    MarkdownCopyButton(text: raw, label: "Copy Steps")
                }
            }

            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.white.opacity(0.08))
                    Capsule()
                        .fill(allDone ? Palette.green : Color.accentColor)
                        .frame(width: geo.size.width * progress)
                        .animation(.snappy(duration: 0.25), value: progress)
                }
            }
            .frame(height: 3.5)

            VStack(alignment: .leading, spacing: 6) {
                ForEach(items.indices, id: \.self) { i in
                    let checked = isChecked(i)
                    Button {
                        withAnimation(.snappy(duration: 0.18)) {
                            overrides[i] = !checked
                        }
                        toggleCount += 1
                    } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: checked ? "checkmark.square.fill" : "square")
                                .font(.body)
                                .foregroundStyle(checked ? Color.accentColor : .secondary)
                                .padding(.top, 1)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(i + 1). \(items[i].title)")
                                    .font(.subheadline.weight(checked ? .regular : .medium))
                                    .foregroundStyle(checked ? .secondary : .primary)
                                    .strikethrough(checked, color: .secondary)
                                    .multilineTextAlignment(.leading)
                                if let detail = items[i].detail {
                                    Text(detail)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .multilineTextAlignment(.leading)
                                }
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(.vertical, 4)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.white.opacity(0.09), lineWidth: 0.5)
        )
        .sensoryFeedback(.selection, trigger: toggleCount)
    }
}

/// Tappable quick-reply follow-up chips at the end of a turn.
struct MarkdownQuickChipsRow: View {
    let chips: [MarkdownQuickChip]
    @Environment(\.markdownQuickReply) private var onQuickReply
    @State private var tapCount = 0

    var body: some View {
        ChipFlowLayout(spacing: 8) {
            ForEach(chips.indices, id: \.self) { i in
                let chip = chips[i]
                Button {
                    tapCount += 1
                    onQuickReply?(chip.prompt)
                } label: {
                    HStack(spacing: 5) {
                        Text(chip.label)
                            .font(.footnote.weight(.medium))
                            .lineLimit(1)
                        Image(systemName: "arrow.up.right")
                            .font(.caption2.weight(.semibold))
                    }
                    .foregroundStyle(onQuickReply != nil ? Color.accentColor : Color.secondary)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(
                        onQuickReply != nil ? Color.accentColor.opacity(0.14) : Color(uiColor: .tertiarySystemFill),
                        in: Capsule()
                    )
                    .overlay(
                        Capsule()
                            .strokeBorder(
                                onQuickReply != nil ? Color.accentColor.opacity(0.32) : Color.clear,
                                lineWidth: 0.75
                            )
                    )
                }
                .buttonStyle(.plain)
                .disabled(onQuickReply == nil)
            }
        }
        .sensoryFeedback(.impact(flexibility: .soft), trigger: tapCount)
    }
}

/// Simple wrapping horizontal flow layout for chips and tags (iOS 17+).
struct ChipFlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? 320
        var x: CGFloat = 0
        var y: CGFloat = 0
        var lineH: CGFloat = 0
        for sub in subviews {
            let s = sub.sizeThatFits(.unspecified)
            if x > 0 && x + s.width > maxW {
                x = 0
                y += lineH + spacing
                lineH = 0
            }
            x += s.width + spacing
            lineH = max(lineH, s.height)
        }
        return CGSize(width: maxW, height: y + lineH)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        var y = bounds.minY
        var lineH: CGFloat = 0
        for sub in subviews {
            let s = sub.sizeThatFits(.unspecified)
            if x > bounds.minX && x + s.width > bounds.maxX {
                x = bounds.minX
                y += lineH + spacing
                lineH = 0
            }
            sub.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(s))
            x += s.width + spacing
            lineH = max(lineH, s.height)
        }
    }
}

struct MarkdownSummaryCard: View {
    let title: String
    let rows: [MarkdownSummaryRow]
    let raw: String
    let closed: Bool
    var anchor: String? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                Spacer(minLength: 4)
                if closed && copyable {
                    if let pinContext, let anchor {
                        MarkdownPinButton(anchor: anchor, title: title, excerpt: raw, context: pinContext)
                    }
                    MarkdownCopyButton(text: raw, label: "Copy Summary")
                }
            }
            VStack(spacing: 0) {
                ForEach(rows.indices, id: \.self) { i in
                    let r = rows[i]
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text(r.key)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(minWidth: 92, alignment: .leading)
                        Text(r.value)
                            .font(.subheadline.weight(r.tone == .neutral ? .regular : .medium))
                            .foregroundStyle(toneColor(r.tone))
                            .frame(maxWidth: .infinity, alignment: .leading)
                        if let badge = r.badge {
                            Text(badge)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Color.accentColor)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(Color.accentColor.opacity(0.15), in: Capsule())
                        }
                    }
                    .padding(.vertical, 7)
                    if i + 1 < rows.count { Divider() }
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.white.opacity(0.09), lineWidth: 0.5)
        )
    }

    private func toneColor(_ tone: MarkdownSummaryTone) -> Color {
        switch tone {
        case .neutral: return .primary
        case .ok: return Palette.green
        case .warn: return Palette.orange
        case .danger: return Palette.red
        case .accent: return Color.accentColor
        }
    }
}

struct MarkdownCompareCards: View {
    let options: [MarkdownCompareOption]
    let raw: String
    let closed: Bool
    var anchor: String? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if closed && copyable {
                HStack(spacing: 4) {
                    Text("Comparison (\(options.count))")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Spacer()
                    if let pinContext, let anchor {
                        MarkdownPinButton(anchor: anchor, title: "Comparison", excerpt: raw, context: pinContext)
                    }
                    MarkdownCopyButton(text: raw, label: "Copy Comparison")
                }
            }
            ForEach(options.indices, id: \.self) { i in
                let opt = options[i]
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Text(opt.title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.primary)
                        if opt.recommended {
                            Text("Recommended")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Palette.green)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(Palette.green.opacity(0.16), in: Capsule())
                        }
                        Spacer(minLength: 0)
                    }
                    if let summary = opt.summary {
                        Text(summary)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    ForEach(opt.points.indices, id: \.self) { j in
                        let pt = opt.points[j]
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Image(systemName: pointIcon(pt.kind))
                                .font(.caption2.weight(.bold))
                                .foregroundStyle(pointColor(pt.kind))
                            Text(pt.text)
                                .font(.footnote)
                                .foregroundStyle(.primary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    opt.recommended ? Color.accentColor.opacity(0.08) : Palette.cell,
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(
                            opt.recommended ? Color.accentColor.opacity(0.42) : Color.white.opacity(0.08),
                            lineWidth: opt.recommended ? 1 : 0.5
                        )
                )
            }
        }
    }

    private func pointIcon(_ kind: MarkdownComparePointKind) -> String {
        switch kind {
        case .pro: return "plus.circle.fill"
        case .con: return "minus.circle.fill"
        case .note: return "circle.fill"
        }
    }

    private func pointColor(_ kind: MarkdownComparePointKind) -> Color {
        switch kind {
        case .pro: return Palette.green
        case .con: return Palette.red
        case .note: return .secondary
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

    @State private var localChecked: Bool? = nil
    @State private var toggleCount = 0

    private var effectiveChecked: Bool? {
        guard let initial = item.task else { return nil }
        return localChecked ?? initial
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            markerView
            MarkdownBlocksView(blocks: item.blocks, depth: depth + 1)
                .opacity(effectiveChecked == true ? 0.65 : 1.0)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .sensoryFeedback(.selection, trigger: toggleCount)
    }

    @ViewBuilder
    private var markerView: some View {
        if let done = effectiveChecked {
            Button {
                withAnimation(.snappy(duration: 0.16)) {
                    localChecked = !done
                }
                toggleCount += 1
            } label: {
                Image(systemName: done ? "checkmark.square.fill" : "square")
                    .foregroundStyle(done ? Color.accentColor : Color.secondary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(done ? "Checked" : "Unchecked")
        } else {
            Text(marker)
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
    }
}

/// A simple grid that scrolls sideways when it is wider than the screen.
struct MarkdownTableView: View {
    let table: MarkdownTable
    var anchor: String? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext

    @State private var viewport: CGFloat = 0
    @State private var content: CGFloat = 0
    @State private var offset: CGFloat = 0
    private let space = "markdown-table"

    private var overflow: CGFloat { max(content - viewport, 0) }
    private var overflows: Bool { overflow > 1 }

    private var tablePinTitle: String {
        let cols = table.header.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.prefix(3)
        return cols.isEmpty ? "Pinned table" : "Table: " + cols.joined(separator: " · ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if copyable {
                HStack(spacing: 2) {
                    Spacer(minLength: 0)
                    if let pinContext, let anchor {
                        MarkdownPinButton(
                            anchor: anchor,
                            title: tablePinTitle,
                            excerpt: table.markdown,
                            context: pinContext
                        )
                    }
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
