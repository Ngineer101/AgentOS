import SwiftUI

// MARK: - Side questions

/// The slash commands for what is typed, in a box over the message box: a
/// row each, at most four and a half rows tall (the half says there are
/// more), then it scrolls.
struct SlashCommandList: View {
    let items: [SlashItem]
    let onPick: (SlashItem) -> Void

    @ScaledMetric(relativeTo: .body) private var rowHeight: CGFloat = 52

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 22, style: .continuous)
        ScrollView {
            LazyVStack(spacing: 0) {
                ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                    Button {
                        onPick(item)
                    } label: {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(item.command)
                                .font(.body)
                                .foregroundStyle(.primary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            if !item.what.isEmpty {
                                Text(item.what)
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                        }
                        .padding(.horizontal, 16)
                        .frame(maxWidth: .infinity, minHeight: rowHeight, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(item.what.isEmpty ? item.command : "\(item.command), \(item.what)")
                    .overlay(alignment: .bottom) {
                        if index < items.count - 1 {
                            Divider().padding(.leading, 16)
                        }
                    }
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(CGFloat(items.count), 4.5) * rowHeight)
        .background(Color(uiColor: .secondarySystemBackground), in: shape)
        .clipShape(shape)
        .overlay(shape.strokeBorder(Color.white.opacity(0.1), lineWidth: 0.5))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Commands")
    }
}

/// Side conversations (`/btw`): one tab each, the question, the streamed
/// answer and a field for follow-ups. Asked in a fork of the conversation,
/// so the session itself is not interrupted.
struct SideQuestionsSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let sessionId: String
    @Binding var selection: String?

    @State private var followUp = ""
    @State private var sending = false
    @State private var error: String?

    private var sides: [SideConversation] { model.sideConversations(sessionId) }
    private var current: SideConversation? {
        sides.first { $0.id == selection } ?? sides.last
    }
    private var canAsk: Bool {
        guard let s = model.session(sessionId) else { return false }
        return model.link.isOnline && !SessionStateName.isTerminal(s.state) && !s.isArchived
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                tabs
                Divider().opacity(0.5)
                if let c = current {
                    conversation(c)
                } else {
                    ContentUnavailableView(
                        "No Side Questions",
                        systemImage: "bubble.left.and.text.bubble.right",
                        description: Text("Start one with /btw and your question.")
                    )
                }
            }
            .navigationTitle("Side Questions")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        dismiss()
                    } label: {
                        ToolbarIcon(systemName: "xmark")
                    }
                    .accessibilityLabel("Close")
                }
            }
            .safeAreaInset(edge: .bottom) {
                if current != nil { followUpBar }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackgroundInteraction(.enabled(upThrough: .medium))
        .onChange(of: sides.map(\.id)) { _, ids in
            if ids.isEmpty { dismiss() }
        }
    }

    /// One pill per conversation; the selected one closes with its ×.
    private var tabs: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(sides) { side in
                        let selected = side.id == current?.id
                        HStack(spacing: 6) {
                            if side.isAnswering {
                                ProgressView().controlSize(.mini)
                            }
                            Text(side.title)
                                .font(.subheadline.weight(selected ? .semibold : .regular))
                                .lineLimit(1)
                                .truncationMode(.tail)
                                .frame(maxWidth: 180, alignment: .leading)
                                .fixedSize(horizontal: true, vertical: false)
                            if selected {
                                Button {
                                    close(side.id)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .symbolRenderingMode(.hierarchical)
                                        .font(.subheadline)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Close “\(side.title)”")
                            }
                        }
                        .foregroundStyle(selected ? Color.white : Color.primary)
                        .padding(.leading, 14)
                        .padding(.trailing, selected ? 8 : 14)
                        .frame(height: 34)
                        .background(selected ? Color.accentColor : Palette.cell, in: Capsule())
                        .contentShape(Capsule())
                        .onTapGesture { selection = side.id }
                        .accessibilityElement(children: .contain)
                        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
                        .id(side.id)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
            }
            .onAppear { if let id = current?.id { proxy.scrollTo(id) } }
            .onChange(of: selection) { _, id in
                if let id { withAnimation { proxy.scrollTo(id) } }
            }
        }
    }

    private func conversation(_ c: SideConversation) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text("Asked in a fork of the conversation. The session carries on undisturbed.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity)
                        .multilineTextAlignment(.center)
                    ForEach(Array(c.turns.enumerated()), id: \.offset) { _, turn in
                        PromptBubble(text: turn.question, pending: turn.pending)
                            .padding(.leading, 56)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                        if !turn.answer.isEmpty {
                            MarkdownView(text: turn.answer, streaming: !turn.done)
                                .equatable()
                        } else if turn.error == nil && !turn.done {
                            Label(turn.pending ? "Sending…" : "Thinking…", systemImage: "ellipsis")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .symbolEffect(.variableColor.iterative, options: .repeating)
                        }
                        if let err = turn.error {
                            Label(err, systemImage: "exclamationmark.triangle")
                                .font(.caption)
                                .foregroundStyle(Palette.red)
                        }
                    }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .padding(16)
            }
            .scrollDismissesKeyboard(.interactively)
            .startsAtBottom()
            .pinsToBottom(proxy)
            .onAppear { DispatchQueue.main.async { proxy.scrollToBottom(animated: false) } }
            .onChange(of: c) { _, _ in proxy.scrollTo("bottom", anchor: .bottom) }
        }
        // Each conversation gets its own scroll view, so switching tabs
        // opens the other one at its end rather than at this one's offset.
        .id(c.id)
    }

    private var followUpBar: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let error {
                Text(error).font(.footnote).foregroundStyle(Palette.red).padding(.horizontal, 6)
            }
            HStack(alignment: .bottom, spacing: 4) {
                TextField(canAsk ? "Ask a follow-up" : "Follow-ups need a live session", text: $followUp, axis: .vertical)
                    .lineLimit(1...4)
                    .disabled(!canAsk)
                    .padding(.vertical, 11)
                    .padding(.leading, 16)
                    .submitLabel(.send)
                Button {
                    ask()
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.body.weight(.semibold))
                        .foregroundStyle(.white)
                        .frame(width: 32, height: 32)
                        .background(Color.accentColor, in: Circle())
                }
                .buttonStyle(.plain)
                .padding(.bottom, 6)
                .disabled(!canSendFollowUp)
                .opacity(canSendFollowUp ? 1 : 0.4)
                .accessibilityLabel("Send follow-up")
            }
            .padding(.trailing, 6)
            .frame(minHeight: 44)
            .glassSurface(RoundedRectangle(cornerRadius: 22, style: .continuous))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
    }

    private var canSendFollowUp: Bool {
        canAsk && !sending && !(current?.isAnswering ?? true)
            && !followUp.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func ask() {
        guard let c = current, canSendFollowUp else { return }
        let text = followUp
        followUp = ""
        sending = true
        Task {
            do {
                try await model.sideAsk(sessionId: sessionId, sideId: c.id, text: text)
                error = nil
            } catch {
                if followUp.isEmpty { followUp = text }
                self.error = userMessage(for: error)
            }
            sending = false
        }
    }

    private func close(_ id: String) {
        let ids = sides.map(\.id)
        if let i = ids.firstIndex(of: id) {
            let rest = ids.filter { $0 != id }
            selection = rest.isEmpty ? nil : rest[min(i, rest.count - 1)]
        }
        withAnimation { model.closeSide(id) }
    }
}
