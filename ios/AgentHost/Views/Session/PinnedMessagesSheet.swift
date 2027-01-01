import SwiftUI
import UIKit

/// Compact translucent top bar pinned above the session transcript whenever
/// this session has pinned messages or Markdown sections. Tapping the title
/// jumps directly to the pinned message; tapping the trailing pill opens
/// `PinnedMessagesSheet` to read all pinned items in full Markdown without
/// losing your place at the bottom of the chat.
struct SessionPinnedBar: View {
    let pins: [MessagePinModel]
    var onJump: (Int64) -> Void
    var onOpenSheet: () -> Void

    @State private var index = 0
    @State private var taps = 0

    private var safeIndex: Int {
        guard !pins.isEmpty else { return 0 }
        return min(index, pins.count - 1)
    }

    var body: some View {
        if !pins.isEmpty {
            let current = pins[safeIndex]
            let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
            HStack(spacing: 8) {
                Button {
                    taps += 1
                    onJump(current.eventSeq)
                } label: {
                    HStack(spacing: 7) {
                        Image(systemName: "pin.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(Color.accentColor)
                        Text(current.kind.label)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(Color.accentColor)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Color.accentColor.opacity(0.16), in: Capsule())
                        Text(current.title)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Jump to pinned \(current.kind.label): \(current.title)")

                if pins.count > 1 {
                    HStack(spacing: 2) {
                        Button {
                            withAnimation(.snappy(duration: 0.18)) {
                                index = safeIndex == 0 ? pins.count - 1 : safeIndex - 1
                            }
                        } label: {
                            Image(systemName: "chevron.up")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .frame(width: 24, height: 24)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Previous pinned message")

                        Text("\(safeIndex + 1)/\(pins.count)")
                            .font(.caption2.monospacedDigit().weight(.medium))
                            .foregroundStyle(.secondary)

                        Button {
                            withAnimation(.snappy(duration: 0.18)) {
                                index = (safeIndex + 1) % pins.count
                            }
                        } label: {
                            Image(systemName: "chevron.down")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .frame(width: 24, height: 24)
                                .contentShape(Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Next pinned message")
                    }
                }

                Button {
                    onOpenSheet()
                } label: {
                    HStack(spacing: 4) {
                        Text(pins.count == 1 ? "Open" : "\(pins.count)")
                            .font(.caption.weight(.semibold))
                        Image(systemName: "chevron.right")
                            .font(.caption2.weight(.bold))
                    }
                    .foregroundStyle(Color.accentColor)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(Color.accentColor.opacity(0.15), in: Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("View all \(pins.count) pinned items")
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .glassSurface(shape)
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 2)
            .sensoryFeedback(.impact(flexibility: .soft), trigger: taps)
            .onChange(of: pins.count) { _, newCount in
                if newCount > 0 && index >= newCount {
                    index = newCount - 1
                }
            }
        }
    }
}

/// Native sheet showing every pinned message or Markdown section for a session
/// rendered in full rich Markdown (checkable steps, callouts, tables, diagrams),
/// with one-tap Jump, Copy, Rename, and Unpin.
struct PinnedMessagesSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let sessionId: String
    var onJump: (Int64) -> Void

    @State private var renamingPin: MessagePinModel?
    @State private var renameText = ""
    @State private var copiedPinId: String?

    private var pins: [MessagePinModel] {
        model.activeMessagePins(for: sessionId)
    }

    var body: some View {
        NavigationStack {
            Group {
                if pins.isEmpty {
                    ContentUnavailableView(
                        "No Pinned Messages",
                        systemImage: "pin",
                        description: Text("Pin any prompt, reply, or Markdown section to keep steps and references handy while you chat.")
                    )
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 14) {
                            ForEach(pins) { pin in
                                pinCard(pin)
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 12)
                    }
                }
            }
            .background(Color(uiColor: .systemGroupedBackground).ignoresSafeArea())
            .navigationTitle("Pinned")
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
            }
            .alert("Rename Pin", isPresented: Binding(
                get: { renamingPin != nil },
                set: { if !$0 { renamingPin = nil } }
            )) {
                TextField("Title", text: $renameText)
                    .submitLabel(.done)
                Button("Cancel", role: .cancel) { renamingPin = nil }
                Button("Save") {
                    if let pin = renamingPin {
                        let title = renameText
                        renamingPin = nil
                        Task { await model.renameMessagePin(sessionId: sessionId, pinId: pin.pinId, title: title) }
                    }
                }
            } message: {
                Text("Give this pinned item a short label so it’s easy to spot.")
            }
            .onChange(of: renameText) { _, val in
                if val.count > RPC.maxMessagePinTitle {
                    renameText = String(val.prefix(RPC.maxMessagePinTitle))
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private func pinCard(_ pin: MessagePinModel) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 8) {
                Text(pin.kind.label)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.accentColor.opacity(0.15), in: Capsule())

                Text(pin.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)

                Button {
                    let seq = pin.eventSeq
                    dismiss()
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                        onJump(seq)
                    }
                } label: {
                    Label("Jump", systemImage: "arrow.up.right")
                        .labelStyle(.titleAndIcon)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(Color.accentColor.opacity(0.14), in: Capsule())
                }
                .buttonStyle(.plain)

                Menu {
                    Button {
                        UIPasteboard.general.string = pin.excerpt
                        copiedPinId = pin.pinId
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                            if copiedPinId == pin.pinId { copiedPinId = nil }
                        }
                    } label: {
                        Label(copiedPinId == pin.pinId ? "Copied" : "Copy Text", systemImage: "doc.on.doc")
                    }
                    Button {
                        renameText = pin.title
                        renamingPin = pin
                    } label: {
                        Label("Rename…", systemImage: "pencil")
                    }
                    Button(role: .destructive) {
                        Task { await model.removeMessagePin(sessionId: sessionId, pinId: pin.pinId) }
                    } label: {
                        Label("Unpin", systemImage: "pin.slash")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.body)
                        .foregroundStyle(.secondary)
                        .frame(width: 28, height: 28)
                        .contentShape(Circle())
                }
                .accessibilityLabel("Pin actions")
            }

            Divider()

            MarkdownView(text: pin.excerpt)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.white.opacity(0.08), lineWidth: 0.5)
        )
    }
}
