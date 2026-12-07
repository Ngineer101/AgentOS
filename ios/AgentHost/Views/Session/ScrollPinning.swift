import SwiftUI

/// Keeps the transcript on its last message as rows, streamed text and
/// sent prompts arrive, while respecting when the reader scrolls up.
struct FollowsBottom: ViewModifier {
    let proxy: ScrollViewProxy
    @Binding var pinned: Bool
    let rowCount: Int
    let streamingText: String?
    let pendingCount: Int
    let working: String?

    @State private var appearedAt: Date?

    /// True right after opening a session, while `events.subscribe` replays
    /// historical events one notification at a time: jump immediately instead
    /// of queuing overlapping animations that pause `PinsToBottom`.
    private var isInitialReplay: Bool {
        appearedAt.map { Date().timeIntervalSince($0) < 0.75 } ?? true
    }

    func body(content: Content) -> some View {
        content
            .onChange(of: rowCount) { old, new in
                guard pinned || old == 0 else { return }
                let animate = !isInitialReplay && old > 0 && new - old <= 2
                proxy.scrollToBottom(animated: animate)
            }
            .onChange(of: streamingText) { _, _ in
                guard pinned else { return }
                proxy.scrollTo("bottom", anchor: .bottom)
            }
            // Sent: always re-pin so the new message and "Working…" come into view.
            .onChange(of: pendingCount) { old, new in
                if new > old { pinned = true }
                guard pinned else { return }
                proxy.scrollToBottom(animated: !isInitialReplay)
            }
            .onChange(of: working) { _, _ in
                guard pinned else { return }
                proxy.scrollToBottom(animated: !isInitialReplay)
            }
            .onAppear {
                appearedAt = Date()
                pinned = true
                // onAppear runs before the first layout, when scrollTo has
                // nothing to scroll; wait a turn so it lands.
                let isPinned = $pinned
                DispatchQueue.main.async {
                    if isPinned.wrappedValue { proxy.scrollToBottom(animated: false) }
                }
            }
    }
}

extension ScrollViewProxy {
    /// Scrolls to the `"bottom"` marker at the end of a conversation.
    func scrollToBottom(animated: Bool) {
        if animated {
            withAnimation { scrollTo("bottom", anchor: .bottom) }
        } else {
            scrollTo("bottom", anchor: .bottom)
        }
    }
}

extension View {
    /// Opens a scroll view at its end, like Messages. Only the initial
    /// offset: a short conversation still sits at the top.
    @ViewBuilder
    func startsAtBottom() -> some View {
        if #available(iOS 18, *) {
            defaultScrollAnchor(.bottom, for: .initialOffset)
        } else {
            self
        }
    }

    /// Holds a conversation on its last message while the reader is there,
    /// whatever resizes it. See `PinsToBottom`.
    @ViewBuilder
    func pinsToBottom(_ proxy: ScrollViewProxy) -> some View {
        if #available(iOS 18, *) {
            modifier(OwnedPinsToBottom(proxy: proxy))
        } else {
            self
        }
    }

    /// Holds a conversation on its last message while `pinned` is true,
    /// exposing `pinned` so `FollowsBottom` respects manual scroll-up.
    @ViewBuilder
    func pinsToBottom(_ proxy: ScrollViewProxy, pinned: Binding<Bool>) -> some View {
        if #available(iOS 18, *) {
            modifier(PinsToBottom(proxy: proxy, pinned: pinned))
        } else {
            self
        }
    }
}

@available(iOS 18, *)
private struct OwnedPinsToBottom: ViewModifier {
    let proxy: ScrollViewProxy
    @State private var pinned = true

    func body(content: Content) -> some View {
        content.modifier(PinsToBottom(proxy: proxy, pinned: $pinned))
    }
}

/// Keeps a scroll view at its end until the reader scrolls away from it,
/// re-anchoring whenever content, container, or bottom inset (keyboard /
/// composer bar) changes while pinned.
@available(iOS 18, *)
private struct PinsToBottom: ViewModifier {
    let proxy: ScrollViewProxy
    /// At the end, or not yet scrolled away from it by the reader.
    @Binding var pinned: Bool
    @State private var phase: ScrollPhase = .idle
    @State private var gap: CGFloat = 0

    /// How far above the end the reader can stop and still count as there.
    private static let slack: CGFloat = 40

    private struct Metrics: Equatable {
        var contentHeight: CGFloat
        var containerHeight: CGFloat
        var bottomInset: CGFloat
        /// From the current scroll offset to the true bottom (clamped to
        /// `-contentInsets.top` for short conversations): zero at the end,
        /// positive when scrolled up, negative if overshot past the end.
        var gap: CGFloat
    }

    func body(content: Content) -> some View {
        content
            .onScrollGeometryChange(for: Metrics.self) { g in
                let maxOffset = max(
                    -g.contentInsets.top,
                    g.contentSize.height + g.contentInsets.bottom - g.containerSize.height
                )
                return Metrics(
                    contentHeight: g.contentSize.height,
                    containerHeight: g.containerSize.height,
                    bottomInset: g.contentInsets.bottom,
                    gap: maxOffset - g.contentOffset.y
                )
            } action: { old, new in
                gap = new.gap
                if new.gap <= Self.slack {
                    pinned = true
                } else if readerScrolling {
                    // Only the reader unpins: content growing below the
                    // view while pinned is what gets scrolled to.
                    pinned = false
                }
                guard pinned, phase == .idle else { return }
                // Not on a gap alone opening above the end: that is the
                // reader's first drag, before its phase arrives.
                let resized = new.contentHeight != old.contentHeight
                    || new.containerHeight != old.containerHeight
                    || new.bottomInset != old.bottomInset
                if resized || new.gap < -1 {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
            .onScrollPhaseChange { old, new in
                phase = new
                // An animated scroll to the end (a message arriving) can be
                // cut short by layout updates on the way; finish it.
                if old == .animating, new == .idle, pinned, abs(gap) > 1 {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
    }

    private var readerScrolling: Bool {
        phase == .tracking || phase == .interacting || phase == .decelerating
    }
}
