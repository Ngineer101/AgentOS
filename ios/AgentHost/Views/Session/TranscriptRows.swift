import SwiftUI
import UIKit

extension TranscriptRow {
    var isApprovalRequest: Bool {
        if case .approvalRequested = self { return true }
        return false
    }

    var approvalId: String? {
        if case let .approvalRequested(_, approval, _, _) = self { return approval?.approvalId }
        return nil
    }
}

// MARK: - Rows

struct TranscriptRowView: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String
    let row: TranscriptRow
    var canFork: Bool = false
    var editablePrompts: Set<Int64> = []
    var editingPromptSeq: Int64? = nil
    var highlightedSeq: Int64? = nil
    var onApproval: (PendingApprovalModel) -> Void
    var onSubagent: (String) -> Void = { _ in }
    /// "Sign In to …" under a session that failed for want of a login.
    var onSignIn: (AgentLoginTarget) -> Void = { _ in }
    var onForkCursor: (String) -> Void = { _ in }
    var onOpenSession: (String) -> Void = { _ in }
    var onEditPrompt: (Int64, String, [AttachmentInfo]) -> Void = { _, _, _ in }
    var onQuickReply: ((String) -> Void)? = nil

    private var canPin: Bool {
        model.hostSupportsMessagePins || model.isDemo
    }

    private var isHighlighted: Bool {
        highlightedSeq == row.eventSeq
    }

    var body: some View {
        rowContent
            .padding(isHighlighted ? 6 : 0)
            .background(
                isHighlighted ? Color.accentColor.opacity(0.14) : Color.clear,
                in: RoundedRectangle(cornerRadius: 14, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(isHighlighted ? Color.accentColor.opacity(0.65) : Color.clear, lineWidth: 1.5)
            )
            .animation(.easeInOut(duration: 0.25), value: isHighlighted)
    }

    @ViewBuilder
    private var rowContent: some View {
        switch row {
        case let .prompt(seq, text, attachments, device, ts):
            let canEdit = editablePrompts.contains(seq)
            let isEditing = editingPromptSeq == seq
            let isPinned = model.findMessagePin(sessionId: sessionId, eventSeq: seq, blockAnchor: nil) != nil
            VStack(alignment: .trailing, spacing: 4) {
                if !text.isEmpty {
                    PromptBubble(text: text)
                        .contextMenu {
                            if canPin {
                                Button {
                                    Task {
                                        await model.toggleMessagePin(
                                            sessionId: sessionId,
                                            eventSeq: seq,
                                            blockAnchor: nil,
                                            kind: .prompt,
                                            title: nil,
                                            excerpt: text
                                        )
                                    }
                                } label: {
                                    Label(isPinned ? "Unpin Message" : "Pin Message", systemImage: isPinned ? "pin.slash" : "pin")
                                }
                            }
                            Button {
                                UIPasteboard.general.string = text
                            } label: {
                                Label("Copy", systemImage: "doc.on.doc")
                            }
                            if canEdit {
                                Button {
                                    onEditPrompt(seq, text, attachments)
                                } label: {
                                    Label("Edit", systemImage: "pencil")
                                }
                            }
                        }
                }
                if !attachments.isEmpty {
                    PromptAttachmentsView(sessionId: sessionId, attachments: attachments, sentAt: dateFromMillis(ts))
                        .padding(.vertical, 2)
                }
                HStack(spacing: 8) {
                    if isPinned {
                        Button {
                            Task {
                                await model.toggleMessagePin(
                                    sessionId: sessionId,
                                    eventSeq: seq,
                                    blockAnchor: nil,
                                    kind: .prompt,
                                    title: nil,
                                    excerpt: text
                                )
                            }
                        } label: {
                            Label("Pinned", systemImage: "pin.fill")
                                .foregroundStyle(Color.accentColor)
                        }
                        .buttonStyle(.plain)
                    }
                    if isEditing {
                        Text("Editing…")
                            .foregroundStyle(Color.accentColor)
                    } else if canEdit {
                        Button {
                            onEditPrompt(seq, text, attachments)
                        } label: {
                            Label("Edit", systemImage: "pencil")
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(.secondary)
                    }
                    HStack(spacing: 4) {
                        // Only name the device when it was another one.
                        if let d = device, d != model.deviceName { Text(d) }
                        Text(dateFromMillis(ts), style: .time)
                    }
                }
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .padding(.trailing, 4)
            }
            .padding(.leading, 72)
            .frame(maxWidth: .infinity, alignment: .trailing)

        case let .promptNotSent(_, text, attachments, again):
            let canResend = again && !SessionStateName.isTerminal(model.session(sessionId)?.state ?? "")
            VStack(alignment: .trailing, spacing: 4) {
                if !text.isEmpty {
                    PromptBubble(text: text, pending: true)
                }
                if !attachments.isEmpty {
                    PromptAttachmentsView(sessionId: sessionId, attachments: attachments)
                        .opacity(0.7)
                }
                HStack(spacing: 8) {
                    Text("Not Sent").foregroundStyle(.secondary)
                    if canResend {
                        Button("Send Again") {
                            model.sendPrompt(sessionId: sessionId, text: text, attachments: attachments)
                        }
                        .buttonStyle(.borderless)
                    }
                }
                .font(.caption2)
                .padding(.trailing, 4)
            }
            .padding(.leading, 72)
            .frame(maxWidth: .infinity, alignment: .trailing)

        case let .agentMessage(seq, text):
            let eventPins = model.messagePins(for: sessionId).filter { $0.eventSeq == seq }
            let wholePinned = eventPins.contains { $0.blockAnchor == nil }
            let pinnedAnchors = Set(eventPins.compactMap(\.blockAnchor))
            let pinCtx: MarkdownPinContext? = canPin ? MarkdownPinContext(
                sessionId: sessionId,
                eventSeq: seq,
                pinnedAnchors: pinnedAnchors,
                onTogglePin: { anchor, title, excerpt in
                    Task {
                        await model.toggleMessagePin(
                            sessionId: sessionId,
                            eventSeq: seq,
                            blockAnchor: anchor,
                            kind: .section,
                            title: title,
                            excerpt: excerpt
                        )
                    }
                }
            ) : nil
            VStack(alignment: .leading, spacing: 6) {
                if wholePinned {
                    Button {
                        Task {
                            await model.toggleMessagePin(
                                sessionId: sessionId,
                                eventSeq: seq,
                                blockAnchor: nil,
                                kind: .reply,
                                title: nil,
                                excerpt: text
                            )
                        }
                    } label: {
                        Label("Pinned reply", systemImage: "pin.fill")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(Color.accentColor)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Color.accentColor.opacity(0.14), in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
                MarkdownView(text: text, pinnedAnchors: pinnedAnchors)
                    .equatable()
                    .environment(\.markdownPinContext, pinCtx)
                    .environment(\.markdownQuickReply, onQuickReply)
            }
            .contextMenu {
                if canPin {
                    Button {
                        Task {
                            await model.toggleMessagePin(
                                sessionId: sessionId,
                                eventSeq: seq,
                                blockAnchor: nil,
                                kind: .reply,
                                title: nil,
                                excerpt: text
                            )
                        }
                    } label: {
                        Label(wholePinned ? "Unpin Reply" : "Pin Reply", systemImage: wholePinned ? "pin.slash" : "pin")
                    }
                }
                Button {
                    UIPasteboard.general.string = text
                } label: {
                    Label("Copy Reply", systemImage: "doc.on.doc")
                }
            }

        case let .decisionResolved(seq, title, labels, answers, note, deferred, timedOut, withdrawn):
            ResolvedDecisionRow(
                sessionId: sessionId,
                seq: seq,
                title: title,
                labels: labels,
                answers: answers,
                note: note,
                deferred: deferred,
                timedOut: timedOut,
                withdrawn: withdrawn
            )

        case let .agentFile(_, file, ts):
            AgentFileView(sessionId: sessionId, file: file, sentAt: dateFromMillis(ts))

        case let .thought(_, text):
            ThoughtRow(text: text)

        case let .tool(t):
            ToolCallRow(tool: t)

        case let .subagent(a):
            SubagentCard(run: a) { onSubagent(a.callId) }

        case let .approvalRequested(_, approval, connector, tool):
            ApprovalRequestRow(approval: approval, connector: connector, tool: tool, onOpen: onApproval)

        case .approvalResolved(_, "withdrawn", _, _):
            Label("Request withdrawn by the agent", systemImage: "arrow.uturn.backward")
                .font(.caption)
                .foregroundStyle(.secondary)

        case let .approvalResolved(_, decision, device, timedOut):
            Label(
                timedOut ? "Approval timed out (denied)" :
                    "\(decision == "approve" ? "Approved" : "Denied")\(device.isEmpty ? "" : " by \(device)")",
                systemImage: decision == "approve" ? "checkmark.seal" : "xmark.seal"
            )
            .font(.caption)
            .foregroundStyle(decision == "approve" ? Color.green : Color.red)

        case let .netDenied(_, host, port, reason):
            BlockedHostRow(sessionId: sessionId, host: host, port: port ?? 443, reason: reason)

        case let .state(_, state, reason, fix, signIn, count):
            if state == SessionStateName.failed {
                SessionFailedRow(
                    sessionId: sessionId,
                    reason: reason,
                    fix: fix,
                    signIn: signIn,
                    count: count,
                    onSignIn: onSignIn
                )
            } else if state == SessionStateName.ended || state == SessionStateName.created {
                Text(state == SessionStateName.ended ? "Session ended" : "Session created")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
            } else {
                EmptyView()
            }

        case let .turnEnd(_, stop, detail, signIn):
            // A normal end of turn needs no marker. A failure gets a card
            // like a blocked host, so a long reason reads at full width
            // instead of wrapping in a narrow column between two rules.
            if stop == "error" {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Turn failed")
                            .font(.caption.bold())
                        if let detail, !detail.isEmpty {
                            Text(detail)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        // Its login ran out: sign in again from here.
                        if signIn, let target = model.signInTarget(for: model.session(sessionId)) {
                            Button("Sign In to \(target.label)") { onSignIn(target) }
                                .buttonStyle(.bordered)
                                .buttonBorderShape(.capsule)
                                .controlSize(.small)
                                .padding(.top, 6)
                        }
                    }
                }
                .transcriptCard()
            } else if stop != "end_turn" {
                HStack(spacing: 10) {
                    VStack { Divider() }
                    Text(turnEndLabel(stop, detail))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .layoutPriority(1)
                    VStack { Divider() }
                }
            }

        case let .forkedFrom(_, origin):
            let title = origin.title?.trimmingCharacters(in: .whitespacesAndNewlines)
            let label = "Forked from \(title?.isEmpty == false ? title! : "previous session")"
            HStack(spacing: 10) {
                VStack { Divider() }
                Button {
                    onOpenSession(origin.sessionId)
                } label: {
                    Label(label, systemImage: "arrow.triangle.branch")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                .buttonStyle(.plain)
                .layoutPriority(1)
                VStack { Divider() }
            }
            .padding(.vertical, 2)

        case let .agentChanged(_, to, from):
            HStack(spacing: 10) {
                VStack { Divider() }
                Label("Continued with \(to)", systemImage: "arrow.left.arrow.right")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .layoutPriority(1)
                VStack { Divider() }
            }
            .padding(.vertical, 2)
            .accessibilityElement(children: .combine)
            .accessibilityHint(from.map { "Handed over from \($0). It was told what came before." }
                ?? "Handed over from another agent. It was told what came before.")

        case let .forkPoint(_, cursorId, hasCheckpoint):
            if canFork {
                HStack(spacing: 10) {
                    VStack { Divider() }
                    Button {
                        onForkCursor(cursorId)
                    } label: {
                        Label("Fork from here", systemImage: "arrow.triangle.branch")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Color.white.opacity(0.06), in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint(hasCheckpoint
                        ? "Starts a new session from this message and can restore files to this point"
                        : "Starts a new session with the conversation up to this point")
                    .layoutPriority(1)
                    VStack { Divider() }
                }
            } else {
                EmptyView()
            }
        }
    }

    private func turnEndLabel(_ stop: String, _ detail: String?) -> String {
        let base: String
        switch stop {
        case "cancelled": base = "Cancelled"
        case "interrupted": base = "Interrupted"
        case "error": base = "Turn failed"
        case "max_tokens": base = "Stopped: token limit"
        case "refusal": base = "Agent refused"
        default: base = stop
        }
        if let d = detail, !d.isEmpty { return "\(base): \(d)" }
        return base
    }
}

/// A session failure rendered as a clean card, matching `turnEnd(stop: "error")`,
/// with a human-readable summary, collapsible raw technical details, copy action,
/// and sign-in or host fix guidance.
struct SessionFailedRow: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String
    let reason: String?
    let fix: String?
    let signIn: Bool
    let count: Int
    var onSignIn: (AgentLoginTarget) -> Void

    @State private var showDetails = false
    @State private var copied = false

    private var summaryAndDetails: (summary: String, details: String?) {
        let trimmed = (reason ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return ("The agent stopped unexpectedly.", nil)
        }
        if trimmed.hasPrefix("the session's worktree "), trimmed.contains(" is not usable") {
            return ("This session's git worktree is damaged or no longer linked to its repository.", trimmed)
        }
        if trimmed.hasPrefix("could not repair the worktree ") {
            return ("Could not repair this session's git worktree.", trimmed)
        }
        if trimmed.hasPrefix("could not create a worktree ") || trimmed.hasPrefix("could not re-create the worktree ") {
            return ("Could not set up the git worktree for this session.", trimmed)
        }
        if trimmed.hasPrefix("workspace folder "), trimmed.hasSuffix(" does not exist") {
            return ("This session's workspace folder no longer exists on the host.", trimmed)
        }
        if trimmed.count > 160 || trimmed.contains("\n") || trimmed.contains(": fatal:") || trimmed.contains(": error:") {
            let firstLine = trimmed.split(separator: "\n", maxSplits: 1).first.map(String.init) ?? trimmed
            let head = firstLine.components(separatedBy: ": fatal:").first?.trimmingCharacters(in: .whitespaces) ?? firstLine
            let clipped = head.count > 140 ? String(head.prefix(139)).trimmingCharacters(in: .whitespaces) + "…" : head
            return (clipped, trimmed)
        }
        return (trimmed, nil)
    }

    var body: some View {
        let info = summaryAndDetails
        let raw = info.details ?? info.summary
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.triangle")
                .foregroundStyle(Palette.red)
                .frame(width: 18)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text("Session failed")
                        .font(.caption.bold())
                    if count > 1 {
                        Text("×\(count)")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 4)
                    if info.details != nil {
                        Button(showDetails ? "Hide" : "Details") {
                            showDetails.toggle()
                        }
                        .font(.caption2)
                        .buttonStyle(.borderless)
                    }
                    Button {
                        UIPasteboard.general.string = raw
                        copied = true
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { copied = false }
                    } label: {
                        Image(systemName: copied ? "checkmark" : "doc.on.doc")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Copy error")
                }
                Text(info.summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                if showDetails, let details = info.details {
                    Text(details)
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.black.opacity(0.18), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                // Its login ran out (or was never made): sign in from here.
                if signIn, let target = model.signInTarget(for: model.session(sessionId)) {
                    Button("Sign In to \(target.label)") { onSignIn(target) }
                        .buttonStyle(.bordered)
                        .buttonBorderShape(.capsule)
                        .controlSize(.small)
                        .padding(.top, 4)
                } else if let fix, !fix.isEmpty {
                    Text("Fix on the host: \(fix)")
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .padding(.top, 2)
                }
            }
        }
        .transcriptCard()
    }
}

/// The sandbox was refused a host: why, and (on hosts that can) a button
/// that lets this session reach it. Every session is the workspace's rules,
/// which only the desktop changes.
struct BlockedHostRow: View {
    @EnvironmentObject private var model: AppModel
    let sessionId: String
    let host: String
    let port: Int64
    let reason: String

    @State private var sending = false
    @State private var error: String?

    private var target: String { port == 443 ? host : "\(host):\(port)" }
    private var allowed: Bool { model.session(sessionId)?.mayReach(host, port: port) ?? false }
    /// Refusals a button can't help with: the host was allowed, but where
    /// it led was not.
    private var allowable: Bool {
        !["name does not resolve", "resolves to a private or local address", "IP addresses are not on the allow list"].contains(reason)
    }
    private var why: String {
        switch reason {
        case "", "host is not on the allow list": return "Not in this workspace's network rules."
        default: return reason.prefix(1).uppercased() + reason.dropFirst() + "."
        }
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "network.slash")
                .foregroundStyle(Palette.red)
                .frame(width: 18)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text("Blocked \(target)")
                    .font(.subheadline.weight(.semibold))
                    .textSelection(.enabled)
                Text(why)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                if allowed {
                    Label("Allowed in this session", systemImage: "checkmark")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .padding(.top, 2)
                } else if allowable && model.hostSupportsNetworkApprovals {
                    Button("Allow in This Session") { allow() }
                        .buttonStyle(.bordered)
                        .buttonBorderShape(.capsule)
                        .controlSize(.small)
                        .disabled(sending || !model.link.isOnline)
                        .padding(.top, 4)
                    if let error {
                        Text(error).font(.footnote).foregroundStyle(Palette.red)
                    }
                } else if allowable {
                    Text("Add it to the workspace's network rules on the desktop to allow it.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .transcriptCard()
        .accessibilityElement(children: .contain)
    }

    private func allow() {
        sending = true
        error = nil
        Task {
            do {
                try await model.allowHost(sessionId, host: host, port: port)
            } catch {
                self.error = userMessage(for: error)
            }
            sending = false
        }
    }
}

struct ThoughtRow: View {
    let text: String
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button {
                withAnimation(.snappy(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "brain")
                        .font(.caption)
                        .frame(width: 16)
                    Text("Thinking")
                        .font(.footnote)
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                    Spacer(minLength: 0)
                }
                .foregroundStyle(.secondary)
                .padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if expanded {
                Text(text)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 24)
            }
        }
    }
}

extension AnyTransition {
    /// A sent prompt rises into place from the composer, growing from its
    /// bottom trailing corner. It goes without one: the host's copy of the
    /// prompt takes its place in the transcript, so a fade would show both.
    static var promptSent: AnyTransition {
        .asymmetric(
            insertion: .opacity
                .combined(with: .scale(scale: 0.85, anchor: .bottomTrailing))
                .combined(with: .offset(y: 24)),
            removal: .identity
        )
    }
}

/// The user's prompt: light text on a dark grey bubble (white on the
/// tint colour was too low-contrast to read on a phone).
struct PromptBubble: View {
    let text: String
    var pending = false

    /// Drawn as Markdown, as replies are: lists, `code`, emphasis and
    /// links you typed, with your line breaks kept.
    var body: some View {
        MarkdownView(text: text, own: true)
            .equatable()
            .foregroundStyle(pending ? Color.secondary : Color.primary)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(Color(uiColor: .systemGray5),
                        in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    }
}

/// A tool call as one compact row (icon, command or summary, status);
/// tap to see the arguments and output.
struct ToolCallRow: View {
    @EnvironmentObject private var model: AppModel
    let tool: ToolRow
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button {
                withAnimation(.snappy(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    if let c = tool.connectorName, model.connectorIcon(id: nil, name: c) != nil {
                        ConnectorIcon(id: nil, name: c, size: 16)
                    } else {
                        Image(systemName: summary.icon)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(width: 16)
                    }
                    Text(summary.text)
                        .font(summary.monospaced ? .caption.monospaced() : .footnote)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if tool.status != "completed" { statusIcon }
                    if tool.ranWithoutAsking {
                        Image(systemName: "bolt.fill")
                            .font(.caption2)
                            .foregroundStyle(.orange)
                            .accessibilityLabel("Ran without asking")
                    }
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(summary.text), \(statusLabel)\(tool.ranWithoutAsking ? ", ran without asking" : "")")
            .accessibilityHint(expanded ? "Hides the details" : "Shows the arguments and output")

            if expanded {
                VStack(alignment: .leading, spacing: 8) {
                    Text(tool.connectorName.map { "\($0) · \(tool.name)" } ?? tool.name)
                        .font(.caption2.bold())
                        .foregroundStyle(.secondary)
                    if !tool.arguments.isNull {
                        CodeBlock(text: tool.arguments.displayText)
                    }
                    if let out = tool.output, !out.isEmpty {
                        Text("Output\(tool.exitCode.map { " (exit \($0))" } ?? "")")
                            .font(.caption2.bold())
                            .foregroundStyle(.secondary)
                        CodeBlock(text: out + (tool.truncated ? "\n… (truncated)" : ""))
                    }
                    if tool.sandboxDenied {
                        Label("Blocked by the sandbox", systemImage: "lock.trianglebadge.exclamationmark")
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var summary: ToolSummary { tool.summary }

    private var statusLabel: String {
        tool.statusLabel
    }

    @ViewBuilder
    private var statusIcon: some View {
        ToolStatusIcon(tool: tool)
    }
}

/// What a tool call did, in a few words, and which kind of action it was
/// (for "Ran 3 commands, opened 2 pages").
struct ToolSummary {
    enum Kind { case command, page, file, connector, other }
    var icon: String
    var text: String
    var monospaced: Bool
    var kind: Kind
}

extension ToolRow {
    var summary: ToolSummary {
        let args = arguments
        if let cmd = args["command"].string ?? args["cmd"].string {
            return ToolSummary(icon: "apple.terminal", text: cmd, monospaced: true, kind: .command)
        }
        if case let .array(parts) = args["command"] {
            return ToolSummary(icon: "apple.terminal", text: parts.compactMap(\.string).joined(separator: " "),
                               monospaced: true, kind: .command)
        }
        if let url = args["url"].string {
            let host = URL(string: url)?.host() ?? url
            return ToolSummary(icon: "globe", text: status == nil ? "Opening \(host)…" : "Opened \(host)",
                               monospaced: false, kind: .page)
        }
        if let path = args["path"].string ?? args["file_path"].string {
            return ToolSummary(icon: "doc.text", text: "\(name) \(URL(fileURLWithPath: path).lastPathComponent)",
                               monospaced: true, kind: .file)
        }
        if let c = connectorName {
            return ToolSummary(icon: "puzzlepiece.extension", text: "\(c) · \(name)", monospaced: false, kind: .connector)
        }
        return ToolSummary(icon: "wrench.and.screwdriver", text: name, monospaced: true, kind: .other)
    }

    var statusLabel: String {
        switch status {
        case nil: return "running"
        case "completed"?: return "done"
        case "denied"?: return "denied"
        default: return "failed"
        }
    }

    var failed: Bool { status != nil && status != "completed" }
}

/// Running, done, denied or failed, as a small symbol.
struct ToolStatusIcon: View {
    let tool: ToolRow

    var body: some View {
        switch tool.status {
        case nil:
            ProgressView().controlSize(.mini)
        case "completed"?:
            Image(systemName: "checkmark").font(.caption2.weight(.semibold)).foregroundStyle(.green)
        case "denied"?:
            Image(systemName: "hand.raised.slash").font(.caption2).foregroundStyle(.orange)
        default:
            // Muted, not red: most failed calls don't change the outcome.
            Image(systemName: tool.sandboxDenied ? "lock.trianglebadge.exclamationmark" : "xmark")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(tool.sandboxDenied ? AnyShapeStyle(.orange) : AnyShapeStyle(.tertiary))
        }
    }
}

/// A transcript row, or a run of tool calls and thinking shown as one line.
enum TranscriptItem: Identifiable {
    case row(TranscriptRow)
    case activity(id: String, rows: [TranscriptRow])

    var id: String {
        switch self {
        case let .row(r): return r.id
        case let .activity(id, _): return id
        }
    }
}

/// Fold each run of two or more tool calls and thoughts into one item, the
/// way Claude's app shows a turn's work.
func groupActivity(_ rows: [TranscriptRow]) -> [TranscriptItem] {
    var items: [TranscriptItem] = []
    var run: [TranscriptRow] = []
    func flush() {
        if run.count >= 2, run.contains(where: { if case .tool = $0 { return true }; return false }) {
            items.append(.activity(id: "g" + run[0].id, rows: run))
        } else {
            items.append(contentsOf: run.map(TranscriptItem.row))
        }
        run = []
    }
    for r in rows {
        switch r {
        case .tool, .thought: run.append(r)
        default:
            flush()
            items.append(.row(r))
        }
    }
    flush()
    return items
}

/// "Ran 3 commands, opened 2 pages ›": tap to see each call. While a call
/// runs, the line says what it is doing.
struct ActivityGroupRow: View {
    let rows: [TranscriptRow]
    @State private var expanded = false

    private var tools: [ToolRow] {
        rows.compactMap { if case let .tool(t) = $0 { return t }; return nil }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button {
                withAnimation(.snappy(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    if let running = tools.last(where: { $0.status == nil }) {
                        ProgressView().controlSize(.mini).frame(width: 16)
                        Text(running.summary.text)
                            .font(running.summary.monospaced ? .caption.monospaced() : .footnote)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    } else {
                        Image(systemName: "checklist")
                            .font(.caption)
                            .frame(width: 16)
                        // No failure count here: a failed call (a grep with
                        // no match, a missing file) is routine and the agent
                        // carries on. Each call still shows its own status.
                        Text(title)
                            .font(.footnote)
                            .lineLimit(1)
                    }
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                    Spacer(minLength: 0)
                }
                .foregroundStyle(.secondary)
                .padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title)
            .accessibilityHint(expanded ? "Hides the steps" : "Shows each step")

            if expanded {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(rows) { r in
                        switch r {
                        case let .tool(t): ToolCallRow(tool: t)
                        case let .thought(_, text): ThoughtRow(text: text)
                        default: EmptyView()
                        }
                    }
                }
                .padding(.leading, 8)
                .overlay(alignment: .leading) {
                    Rectangle().fill(.quaternary).frame(width: 1)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// "Ran 3 commands, opened 2 pages, used 1 tool".
    private var title: String {
        func n(_ k: ToolSummary.Kind) -> Int { tools.filter { $0.summary.kind == k }.count }
        func plural(_ c: Int, _ one: String, _ many: String) -> String { c == 1 ? "1 \(one)" : "\(c) \(many)" }
        var parts: [String] = []
        if n(.command) > 0 { parts.append("ran " + plural(n(.command), "command", "commands")) }
        if n(.page) > 0 { parts.append("opened " + plural(n(.page), "page", "pages")) }
        if n(.file) > 0 { parts.append("worked on " + plural(n(.file), "file", "files")) }
        let other = n(.connector) + n(.other)
        if other > 0 { parts.append("used " + plural(other, "tool", "tools")) }
        if parts.isEmpty { return "Thought" }
        let s = parts.joined(separator: ", ")
        return s.prefix(1).uppercased() + s.dropFirst()
    }
}

/// Monospaced text that scrolls sideways instead of wrapping, with an
/// optional language label (Markdown code fences).
struct CodeBlock: View {
    let text: String
    var language: String? = nil
    var font: Font = .caption2.monospaced()
    /// A Copy button in a header row over the code (a reply's code
    /// blocks), so it never covers a line.
    var copyable = false

    @State private var copies = 0
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if copyable {
                HStack(spacing: 0) {
                    Text(language ?? "")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 8)
                    copyButton
                }
                .padding(.leading, 8)
                .padding(.trailing, 2)
                .padding(.top, 2)
            } else if let language, !language.isEmpty {
                Text(language)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 8)
                    .padding(.top, 6)
            }
            ScrollView(.horizontal) {
                Text(text)
                    .font(font)
                    .textSelection(.enabled)
                    .padding(8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: .tertiarySystemBackground),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    /// Copies the code; a checkmark and "Copied" for a moment after.
    private var copyButton: some View {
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
        .accessibilityLabel(copied ? "Copied" : "Copy Code")
        .sensoryFeedback(.success, trigger: copies)
        .task(id: copies) {
            guard copies > 0 else { return }
            copied = true
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { copied = false }
        }
    }
}

extension View {
    /// The grouped background used for tool calls, blocked hosts and
    /// approval requests in a transcript.
    func transcriptCard() -> some View {
        padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.cell, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

struct StreamingRow: View {
    let streaming: StreamingText

    var body: some View {
        if streaming.kind == EventKind.agentThought {
            Label("Thinking…", systemImage: "brain")
                .font(.caption)
                .foregroundStyle(.secondary)
        } else {
            MarkdownView(text: streaming.text, streaming: true)
                .equatable()
                .opacity(0.85)
        }
    }
}

/// "Working…" with a spinner at the end of the transcript, while the agent
/// is quiet.
struct WorkingRow: View {
    let label: String

    var body: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.mini).frame(width: 16)
            Text(label).font(.footnote)
        }
        .foregroundStyle(.secondary)
        .padding(.vertical, 4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

/// A message the host has that still waits for the agent. `marked`: it is
/// queued behind a turn or held back, so it is dimmed and says "Queued", with
/// a menu to edit or remove it while the session takes messages.
struct QueuedPromptRow: View {
    let sessionId: String
    let prompt: QueuedPrompt
    let marked: Bool
    let canChange: Bool
    var onEdit: () -> Void
    var onRemove: () -> Void

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            if !prompt.text.isEmpty {
                PromptBubble(text: prompt.text, pending: marked)
            }
            if !prompt.attachments.isEmpty {
                PromptAttachmentsView(sessionId: sessionId, attachments: prompt.attachments)
                    .opacity(marked ? 0.7 : 1)
            }
            if marked {
                if canChange {
                    Menu {
                        Button("Edit", systemImage: "pencil", action: onEdit)
                        Button("Remove", systemImage: "trash", role: .destructive, action: onRemove)
                    } label: {
                        HStack(spacing: 4) {
                            Text("Queued")
                            Image(systemName: "ellipsis.circle")
                        }
                    }
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .padding(.trailing, 4)
                } else {
                    Text("Queued")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .padding(.trailing, 4)
                }
            }
        }
        .padding(.leading, 56)
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}

struct PendingPromptRow: View {
    @EnvironmentObject private var model: AppModel
    let prompt: OutgoingPrompt

    var body: some View {
        // On its way: shown as sent (with "Working…" under it), so the
        // round trip to the host never reads as a stall. Dimmed only when
        // it can't go (offline) or didn't (refused).
        let held = !model.link.isOnline || prompt.failure != nil
        VStack(alignment: .trailing, spacing: 4) {
            if !prompt.text.isEmpty {
                PromptBubble(text: prompt.text, pending: held)
            }
            if !prompt.attachments.isEmpty {
                PromptAttachmentsView(sessionId: prompt.sessionId, attachments: prompt.attachments)
                    .opacity(held ? 0.7 : 1)
            }
            if let f = prompt.failure {
                HStack {
                    Text(f).font(.caption2).foregroundStyle(.red)
                    Button("Retry") { model.retryPrompt(prompt.id) }.font(.caption2)
                    Button("Discard", role: .destructive) { model.discardPrompt(prompt.id) }.font(.caption2)
                }
            } else if !model.link.isOnline {
                Label("Waiting for connection", systemImage: "clock")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.leading, 56)
        .frame(maxWidth: .infinity, alignment: .trailing)
    }
}
