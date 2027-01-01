import SwiftUI
import UIKit

/// Native SwiftUI renderer for ```` ```mermaid ```` blocks on iOS.
/// Zero WebView overhead; matches the app's dark system palette, supports
/// horizontal scroll on wide diagrams, source toggle, copy, pin, and a
/// fullscreen pinch-to-zoom viewer sheet.
struct MermaidBlockView: View {
    let source: String
    let closed: Bool
    var anchor: String? = nil

    @Environment(\.markdownCopyable) private var copyable
    @Environment(\.markdownPinContext) private var pinContext
    @State private var showSource = false
    @State private var showFullscreen = false
    @State private var copied = false

    private var diagram: MermaidDiagram? {
        MermaidParser.parse(source)
    }

    var body: some View {
        if let diagram, !showSource {
            VStack(alignment: .leading, spacing: 0) {
                header(kindLabel: diagram.kindLabel)
                Divider()
                ScrollView(.horizontal, showsIndicators: false) {
                    MermaidDiagramCanvas(diagram: diagram)
                        .padding(14)
                }
            }
            .background(Palette.cell, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(Color.white.opacity(0.09), lineWidth: 0.5)
            )
            .sheet(isPresented: $showFullscreen) {
                MermaidFullscreenSheet(diagram: diagram, source: source)
            }
        } else if !closed && diagram == nil {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Drawing diagram…")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.cell, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        } else {
            VStack(alignment: .leading, spacing: 6) {
                if diagram != nil {
                    HStack {
                        Text("Mermaid source")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("View Diagram") {
                            withAnimation(.snappy(duration: 0.2)) { showSource = false }
                        }
                        .font(.caption.weight(.medium))
                        .buttonStyle(.borderless)
                    }
                }
                CodeBlock(text: source, language: "mermaid", font: .footnote.monospaced(), copyable: closed)
            }
        }
    }

    private func header(kindLabel: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "point.3.connected.trianglepath.dotted")
                .font(.caption.weight(.semibold))
                .foregroundStyle(Color.accentColor)
            Text(kindLabel)
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            Spacer(minLength: 4)
            if copyable {
                Button {
                    withAnimation(.snappy(duration: 0.2)) { showSource = true }
                } label: {
                    Image(systemName: "chevron.left.forwardslash.chevron.right")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(width: 30, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("View Mermaid source")

                Button {
                    showFullscreen = true
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(width: 30, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Expand diagram")

                Button {
                    UIPasteboard.general.string = source
                    copied = true
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { copied = false }
                } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(width: 30, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy Mermaid")

                if let pinContext, let anchor {
                    MarkdownPinButton(
                        anchor: anchor,
                        title: kindLabel,
                        excerpt: "```mermaid\n\(source)\n```",
                        context: pinContext
                    )
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
    }
}

/// Interactive fullscreen viewer with pinch-to-zoom and drag panning.
private struct MermaidFullscreenSheet: View {
    @Environment(\.dismiss) private var dismiss
    let diagram: MermaidDiagram
    let source: String

    @State private var scale: CGFloat = 1.0
    @State private var lastScale: CGFloat = 1.0
    @State private var copied = false

    var body: some View {
        NavigationStack {
            ScrollView([.horizontal, .vertical]) {
                MermaidDiagramCanvas(diagram: diagram)
                    .scaleEffect(scale)
                    .padding(24)
                    .frame(minWidth: UIScreen.main.bounds.width, minHeight: 360)
            }
            .gesture(
                MagnificationGesture()
                    .onChanged { value in
                        scale = min(max(lastScale * value, 0.6), 3.0)
                    }
                    .onEnded { _ in
                        lastScale = scale
                    }
            )
            .background(Color.black.ignoresSafeArea())
            .navigationTitle(diagram.kindLabel)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        dismiss()
                    } label: {
                        ToolbarIcon(systemName: "xmark")
                    }
                    .accessibilityLabel("Close")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        UIPasteboard.general.string = source
                        copied = true
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { copied = false }
                    } label: {
                        ToolbarIcon(systemName: copied ? "checkmark" : "doc.on.doc")
                    }
                    .accessibilityLabel("Copy Mermaid source")
                }
            }
        }
    }
}

// MARK: - Diagram Drawing

private struct MermaidDiagramCanvas: View {
    let diagram: MermaidDiagram

    var body: some View {
        switch diagram {
        case let .flowchart(fc), let .state(fc):
            FlowchartCanvasView(chart: fc)
        case let .sequence(seq):
            SequenceCanvasView(seq: seq)
        case let .pie(pie):
            PieDiagramView(pie: pie)
        case let .timeline(tl):
            TimelineDiagramView(timeline: tl)
        case let .mindmap(mm):
            MindmapDiagramView(mindmap: mm)
        }
    }
}

private struct FlowchartCanvasView: View {
    let chart: MermaidFlowchart

    private let nodeW: CGFloat = 132
    private let nodeH: CGFloat = 46
    private let hGap: CGFloat = 44
    private let vGap: CGFloat = 42
    private let pad: CGFloat = 18

    private var horizontal: Bool {
        chart.direction == .leftRight || chart.direction == .rightLeft
    }

    private var layout: (frames: [String: CGRect], size: CGSize) {
        let maxRank = chart.nodes.map(\.rank).max() ?? 0
        var byRank: [Int: [MermaidNode]] = [:]
        for n in chart.nodes { byRank[n.rank, default: []].append(n) }
        let maxLanes = byRank.values.map(\.count).max() ?? 1

        var frames: [String: CGRect] = [:]
        let totalW: CGFloat
        let totalH: CGFloat

        if horizontal {
            let cols = maxRank + 1
            totalW = pad * 2 + CGFloat(cols) * nodeW + CGFloat(max(0, cols - 1)) * hGap
            totalH = pad * 2 + CGFloat(maxLanes) * nodeH + CGFloat(max(0, maxLanes - 1)) * vGap
            for (rank, list) in byRank {
                let effectiveRank = chart.direction == .rightLeft ? (maxRank - rank) : rank
                let x = pad + CGFloat(effectiveRank) * (nodeW + hGap)
                let groupH = CGFloat(list.count) * nodeH + CGFloat(max(0, list.count - 1)) * vGap
                let startY = (totalH - groupH) / 2
                for (i, n) in list.enumerated() {
                    let y = startY + CGFloat(i) * (nodeH + vGap)
                    let size = n.shape == .startEnd ? CGSize(width: 24, height: 24) : CGSize(width: nodeW, height: nodeH)
                    frames[n.id] = CGRect(
                        x: x + (nodeW - size.width) / 2,
                        y: y + (nodeH - size.height) / 2,
                        width: size.width,
                        height: size.height
                    )
                }
            }
        } else {
            let rows = maxRank + 1
            totalW = max(240, pad * 2 + CGFloat(maxLanes) * nodeW + CGFloat(max(0, maxLanes - 1)) * hGap)
            totalH = pad * 2 + CGFloat(rows) * nodeH + CGFloat(max(0, rows - 1)) * vGap
            for (rank, list) in byRank {
                let effectiveRank = chart.direction == .bottomUp ? (maxRank - rank) : rank
                let y = pad + CGFloat(effectiveRank) * (nodeH + vGap)
                let groupW = CGFloat(list.count) * nodeW + CGFloat(max(0, list.count - 1)) * hGap
                let startX = (totalW - groupW) / 2
                for (i, n) in list.enumerated() {
                    let x = startX + CGFloat(i) * (nodeW + hGap)
                    let size = n.shape == .startEnd ? CGSize(width: 24, height: 24) : CGSize(width: nodeW, height: nodeH)
                    frames[n.id] = CGRect(
                        x: x + (nodeW - size.width) / 2,
                        y: y + (nodeH - size.height) / 2,
                        width: size.width,
                        height: size.height
                    )
                }
            }
        }
        return (frames, CGSize(width: totalW, height: totalH))
    }

    var body: some View {
        let info = layout
        ZStack(alignment: .topLeading) {
            Canvas { ctx, _ in
                for edge in chart.edges {
                    guard let fromRect = info.frames[edge.from], let toRect = info.frames[edge.to] else { continue }
                    drawEdge(ctx: &ctx, from: fromRect, to: toRect, edge: edge)
                }
                for node in chart.nodes {
                    guard let rect = info.frames[node.id] else { continue }
                    drawNodeShape(ctx: &ctx, rect: rect, shape: node.shape)
                }
            }
            .frame(width: info.size.width, height: info.size.height)

            // Crisp native SwiftUI text labels over each node & edge.
            ForEach(chart.nodes) { node in
                if let rect = info.frames[node.id], node.shape != .startEnd {
                    Text(node.label)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.primary)
                        .multilineTextAlignment(.center)
                        .lineLimit(2)
                        .padding(.horizontal, 8)
                        .frame(width: rect.width, height: rect.height)
                        .position(x: rect.midX, y: rect.midY)
                }
            }
            ForEach(chart.edges) { edge in
                if let lbl = edge.label, !lbl.isEmpty,
                   let fromRect = info.frames[edge.from],
                   let toRect = info.frames[edge.to]
                {
                    let mid = CGPoint(x: (fromRect.midX + toRect.midX) / 2, y: (fromRect.midY + toRect.midY) / 2)
                    Text(lbl)
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color(uiColor: .systemBackground).opacity(0.92), in: Capsule())
                        .position(mid)
                }
            }
        }
        .frame(width: info.size.width, height: info.size.height)
    }

    private func drawEdge(ctx: inout GraphicsContext, from: CGRect, to: CGRect, edge: MermaidEdge) {
        let start: CGPoint
        let end: CGPoint
        if horizontal {
            let goingRight = to.midX >= from.midX
            start = CGPoint(x: goingRight ? from.maxX : from.minX, y: from.midY)
            end = CGPoint(x: goingRight ? to.minX : to.maxX, y: to.midY)
        } else {
            let goingDown = to.midY >= from.midY
            start = CGPoint(x: from.midX, y: goingDown ? from.maxY : from.minY)
            end = CGPoint(x: to.midX, y: goingDown ? to.minY : to.maxY)
        }

        var path = Path()
        path.move(to: start)
        if horizontal {
            let midX = (start.x + end.x) / 2
            path.addCurve(to: end, control1: CGPoint(x: midX, y: start.y), control2: CGPoint(x: midX, y: end.y))
        } else {
            let midY = (start.y + end.y) / 2
            path.addCurve(to: end, control1: CGPoint(x: start.x, y: midY), control2: CGPoint(x: end.x, y: midY))
        }

        let lineWidth: CGFloat = edge.style == .thick ? 2.4 : 1.4
        let style = edge.style == .dashed
            ? StrokeStyle(lineWidth: lineWidth, lineCap: .round, dash: [5, 4])
            : StrokeStyle(lineWidth: lineWidth, lineCap: .round)
        let color = Color.white.opacity(0.45)
        ctx.stroke(path, with: .color(color), style: style)

        if edge.directed {
            let angle: CGFloat
            if horizontal {
                angle = end.x >= start.x ? 0 : .pi
            } else {
                angle = end.y >= start.y ? .pi / 2 : -.pi / 2
            }
            let len: CGFloat = 7
            let spread: CGFloat = .pi / 6
            var head = Path()
            head.move(to: end)
            head.addLine(to: CGPoint(x: end.x - len * cos(angle - spread), y: end.y - len * sin(angle - spread)))
            head.addLine(to: CGPoint(x: end.x - len * cos(angle + spread), y: end.y - len * sin(angle + spread)))
            head.closeSubpath()
            ctx.fill(head, with: .color(Color.white.opacity(0.65)))
        }
    }

    private func drawNodeShape(ctx: inout GraphicsContext, rect: CGRect, shape: MermaidNodeShape) {
        let fill = Color(uiColor: .tertiarySystemGroupedBackground)
        let stroke = Color.accentColor.opacity(0.55)
        let path: Path
        switch shape {
        case .rect:
            path = Path(roundedRect: rect, cornerRadius: 8)
        case .rounded:
            path = Path(roundedRect: rect, cornerRadius: 14)
        case .stadium:
            path = Path(roundedRect: rect, cornerRadius: rect.height / 2)
        case .circle:
            let side = min(rect.width, rect.height)
            let sq = CGRect(x: rect.midX - side / 2, y: rect.midY - side / 2, width: side, height: side)
            path = Path(ellipseIn: sq)
        case .startEnd:
            path = Path(ellipseIn: rect)
            ctx.fill(path, with: .color(Color.accentColor))
            return
        case .diamond:
            var p = Path()
            p.move(to: CGPoint(x: rect.midX, y: rect.minY))
            p.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
            p.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
            p.addLine(to: CGPoint(x: rect.minX, y: rect.midY))
            p.closeSubpath()
            path = p
        case .cylinder:
            path = Path(roundedRect: rect, cornerRadius: 12)
        }
        ctx.fill(path, with: .color(fill))
        ctx.stroke(path, with: .color(stroke), lineWidth: 1.2)
    }
}

private struct SequenceCanvasView: View {
    let seq: MermaidSequence

    private let colW: CGFloat = 128
    private let headerH: CGFloat = 34
    private let rowH: CGFloat = 46
    private let pad: CGFloat = 16

    var body: some View {
        let totalW = max(240, pad * 2 + CGFloat(seq.participants.count) * colW)
        let totalH = pad * 2 + headerH + CGFloat(max(1, seq.messages.count)) * rowH + 16
        let colCenter: (String) -> CGFloat = { id in
            let idx = seq.participants.firstIndex(where: { $0.id == id }) ?? 0
            return pad + CGFloat(idx) * colW + colW / 2
        }

        ZStack(alignment: .topLeading) {
            Canvas { ctx, _ in
                // Lifelines
                for p in seq.participants {
                    let x = colCenter(p.id)
                    var line = Path()
                    line.move(to: CGPoint(x: x, y: pad + headerH))
                    line.addLine(to: CGPoint(x: x, y: totalH - pad))
                    ctx.stroke(line, with: .color(Color.white.opacity(0.18)), style: StrokeStyle(lineWidth: 1, dash: [4, 4]))
                }
                // Message arrows
                for (i, m) in seq.messages.enumerated() {
                    let y = pad + headerH + CGFloat(i) * rowH + rowH * 0.62
                    let x1 = colCenter(m.from)
                    let x2 = colCenter(m.to)
                    var p = Path()
                    if abs(x2 - x1) < 1 {
                        // Self-call loop
                        p.move(to: CGPoint(x: x1, y: y - 8))
                        p.addLine(to: CGPoint(x: x1 + 28, y: y - 8))
                        p.addLine(to: CGPoint(x: x1 + 28, y: y + 8))
                        p.addLine(to: CGPoint(x: x1, y: y + 8))
                    } else {
                        p.move(to: CGPoint(x: x1, y: y))
                        p.addLine(to: CGPoint(x: x2, y: y))
                    }
                    let style = m.dashed
                        ? StrokeStyle(lineWidth: 1.4, dash: [5, 3])
                        : StrokeStyle(lineWidth: 1.4)
                    ctx.stroke(p, with: .color(Color.accentColor.opacity(0.85)), style: style)
                    let dir: CGFloat = x2 >= x1 ? 1 : -1
                    let tip = CGPoint(x: x2, y: abs(x2 - x1) < 1 ? y + 8 : y)
                    var head = Path()
                    head.move(to: tip)
                    head.addLine(to: CGPoint(x: tip.x - dir * 7, y: tip.y - 4))
                    head.addLine(to: CGPoint(x: tip.x - dir * 7, y: tip.y + 4))
                    head.closeSubpath()
                    ctx.fill(head, with: .color(Color.accentColor))
                }
            }
            .frame(width: totalW, height: totalH)

            // Participant headers
            ForEach(seq.participants) { p in
                Text(p.label)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .padding(.horizontal, 10)
                    .frame(width: colW - 14, height: headerH)
                    .background(Color(uiColor: .tertiarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Color.white.opacity(0.14), lineWidth: 0.5))
                    .position(x: colCenter(p.id), y: pad + headerH / 2)
            }
            // Message labels
            ForEach(Array(seq.messages.enumerated()), id: \.offset) { i, m in
                if !m.text.isEmpty {
                    let y = pad + headerH + CGFloat(i) * rowH + rowH * 0.3
                    let midX = (colCenter(m.from) + colCenter(m.to)) / 2
                    Text(m.text)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1)
                        .background(Palette.cell.opacity(0.92), in: Capsule())
                        .position(x: midX, y: y)
                }
            }
        }
        .frame(width: totalW, height: totalH)
    }
}

private struct PieDiagramView: View {
    let pie: MermaidPie
    private static let colors: [Color] = [.blue, .green, .orange, .purple, .pink, .teal, .yellow, .red]

    var body: some View {
        let total = pie.slices.reduce(0) { $0 + $1.value }
        VStack(alignment: .leading, spacing: 12) {
            if let title = pie.title {
                Text(title).font(.subheadline.weight(.semibold))
            }
            HStack(spacing: 18) {
                Canvas { ctx, size in
                    let center = CGPoint(x: size.width / 2, y: size.height / 2)
                    let radius = min(size.width, size.height) / 2 - 4
                    var start = Angle.degrees(-90)
                    for (i, s) in pie.slices.enumerated() {
                        let sweep = Angle.degrees(360 * (s.value / max(total, 0.0001)))
                        var p = Path()
                        p.move(to: center)
                        p.addArc(center: center, radius: radius, startAngle: start, endAngle: start + sweep, clockwise: false)
                        p.closeSubpath()
                        ctx.fill(p, with: .color(Self.colors[i % Self.colors.count]))
                        start += sweep
                    }
                }
                .frame(width: 120, height: 120)

                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(pie.slices.enumerated()), id: \.offset) { i, s in
                        let pct = Int((s.value / max(total, 0.0001) * 100).rounded())
                        HStack(spacing: 6) {
                            Circle().fill(Self.colors[i % Self.colors.count]).frame(width: 8, height: 8)
                            Text(s.label).font(.caption).foregroundStyle(.primary)
                            Text("\(pct)%").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
    }
}

private struct TimelineDiagramView: View {
    let timeline: MermaidTimeline

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title = timeline.title {
                Text(title).font(.subheadline.weight(.semibold))
            }
            HStack(alignment: .top, spacing: 12) {
                ForEach(timeline.periods) { p in
                    VStack(alignment: .leading, spacing: 6) {
                        Text(p.period)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(Color.accentColor)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(Color.accentColor.opacity(0.14), in: Capsule())
                        ForEach(p.events, id: \.self) { ev in
                            Text(ev)
                                .font(.caption)
                                .foregroundStyle(.primary)
                                .padding(8)
                                .frame(minWidth: 110, alignment: .leading)
                                .background(Color(uiColor: .tertiarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        }
                    }
                }
            }
        }
    }
}

private struct MindmapDiagramView: View {
    let mindmap: MermaidMindmap

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(mindmap.items) { item in
                HStack(spacing: 6) {
                    if item.depth > 0 {
                        Rectangle()
                            .fill(Color.accentColor.opacity(0.35))
                            .frame(width: 10, height: 1.5)
                    }
                    Text(item.label)
                        .font(item.depth == 0 ? .subheadline.weight(.semibold) : .caption)
                        .foregroundStyle(item.depth == 0 ? Color.primary : Color.secondary)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(
                            item.depth == 0 ? Color.accentColor.opacity(0.18) : Color(uiColor: .tertiarySystemGroupedBackground),
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                }
                .padding(.leading, CGFloat(item.depth) * 18)
            }
        }
    }
}
