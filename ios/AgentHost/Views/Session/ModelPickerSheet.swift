import SwiftUI
import UIKit

// MARK: - Model and effort

extension SessionInfo {
    /// The agent's model choice (`model` category).
    var modelOption: SessionConfigOption? { configOption(category: "model") }
    /// Effort (`thought_level` category).
    var effortOption: SessionConfigOption? { configOption(category: "thought_level") }

    /// Speed / fast mode: ACP category `speed` (Claude `off`/`on`, Codex
    /// `off`/`fast`/`ultrafast`), or legacy `id: "fast"` / `model_config` `off`/`on`.
    var fastOption: SessionConfigOption? {
        if let speed = configOptions?.first(where: { $0.category == "speed" && $0.options.count >= 2 }) {
            return speed
        }
        return configOptions?.first { o in
            (o.id == "fast" || (o.category == "model_config" && ["fast", "fast-mode", "speed"].contains(o.id)))
                && Set(o.options.map(\.value)) == ["on", "off"] && o.options.count == 2
        }
    }

    /// When `fastOption` is a two-way toggle (`off` + one active value such as
    /// `on` or `fast`), returns that active value. Nil for 3+ speed tiers.
    var fastToggleValue: String? {
        guard let f = fastOption, f.options.count == 2,
              f.options.contains(where: { $0.value == "off" }) else { return nil }
        return f.options.first(where: { $0.value != "off" })?.value
    }

    /// Additional on/off `model_config` toggles (such as Claude's Ultracode),
    /// excluding whatever `fastOption` already owns.
    var toggleOptions: [SessionConfigOption] {
        let fastId = fastOption?.id
        return (configOptions ?? []).filter { o in
            o.id != fastId && o.category == "model_config"
                && Set(o.options.map(\.value)) == ["on", "off"] && o.options.count == 2
        }
    }

    var isFastMode: Bool { fastOption.map { $0.currentValue != "off" } ?? false }
    var hasModelSettings: Bool { modelOption != nil || effortOption != nil || fastOption != nil || !toggleOptions.isEmpty }
}

/// The label of the composer's model button: the model ("Opus 4.5",
/// "Default" for "Default (recommended)"), a bolt when fast mode is on,
/// and a small chevron. The Select model sheet has the full names.
struct ModelChip: View {
    let title: String
    let fast: Bool
    @Environment(\.isEnabled) private var isEnabled

    /// Nil when the session has no model, effort or fast setting.
    init?(session s: SessionInfo) {
        guard s.hasModelSettings else { return nil }
        title = s.modelOption.map { Self.shortName($0.currentName) }
            ?? s.effortOption.map { "Effort: \($0.currentName)" } ?? "Model"
        fast = s.isFastMode
    }

    /// "Default (recommended)" → "Default"; a name that is only a
    /// parenthetical stays as it is.
    static func shortName(_ name: String) -> String {
        let t = name.trimmingCharacters(in: .whitespaces)
        guard t.hasSuffix(")"), let open = t.lastIndex(of: "(") else { return t }
        let head = t[..<open].trimmingCharacters(in: .whitespaces)
        return head.isEmpty ? t : head
    }

    var body: some View {
        HStack(spacing: 4) {
            Text(title)
                .font(.subheadline)
                .lineLimit(1)
            if fast {
                Image(systemName: "bolt.fill")
                    .font(.caption)
            }
            Image(systemName: "chevron.down")
                .font(.caption2.weight(.semibold))
                .imageScale(.small)
        }
        .foregroundStyle(.secondary)
        .opacity(isEnabled ? 1 : 0.5)
        .padding(.horizontal, 6)
        .frame(minHeight: 36)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Model")
        .accessibilityValue(fast ? "\(title), fast mode" : title)
        .accessibilityHint("Choose the model and effort")
    }
}

/// "Select model": the agent's models, effort as a stepped slider, and
/// fast mode. Each change is sent at once; the sheet stays open.
struct ModelSheet: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let sessionId: String
    var isLive: Bool
    @State private var error: String?

    private var session: SessionInfo? { model.session(sessionId) }

    var body: some View {
        NavigationStack {
            List {
                if let error {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle.fill")
                            .font(.footnote)
                            .foregroundStyle(Palette.red)
                    }
                }
                if let m = session?.modelOption {
                    Section {
                        ForEach(m.options) { o in
                            modelRow(o, selected: o.value == m.currentValue) {
                                guard o.value != m.currentValue else { return }
                                set(m, o.value)
                            }
                        }
                    }
                }
                if let s = session, s.effortOption != nil || s.fastOption != nil || !s.toggleOptions.isEmpty {
                    Section {
                        if let e = s.effortOption {
                            VStack(alignment: .leading, spacing: 10) {
                                HStack {
                                    Text("Effort")
                                    Spacer()
                                    Text(e.currentName)
                                        .foregroundStyle(.secondary)
                                }
                                .accessibilityHidden(true)
                                EffortSlider(option: e) { value in set(e, value) }
                            }
                            .padding(.vertical, 4)
                        }
                        if let f = s.fastOption {
                            if let onVal = s.fastToggleValue {
                                let title = f.name.caseInsensitiveCompare("speed") == .orderedSame ? "Fast mode" : f.name
                                Toggle(title, isOn: Binding(
                                    get: { f.currentValue != "off" },
                                    set: { on in set(f, on ? onVal : "off") }
                                ))
                            } else {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(f.name)
                                    Picker(f.name, selection: Binding(
                                        get: { f.currentValue },
                                        set: { val in
                                            guard val != f.currentValue else { return }
                                            set(f, val)
                                        }
                                    )) {
                                        ForEach(f.options) { opt in
                                            Text(opt.name).tag(opt.value)
                                        }
                                    }
                                    .pickerStyle(.segmented)
                                }
                                .padding(.vertical, 4)
                            }
                        }
                        ForEach(s.toggleOptions) { toggle in
                            Toggle(isOn: Binding(
                                get: { toggle.currentValue == "on" },
                                set: { on in set(toggle, on ? "on" : "off") }
                            )) {
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(toggle.name)
                                    if let d = toggle.description, !d.isEmpty {
                                        Text(d)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                    } footer: {
                        if let f = s.fastOption,
                           let d = (f.options.first(where: { $0.value == f.currentValue })?.description ?? f.description),
                           !d.isEmpty {
                            Text(d)
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .listSectionSpacing(16)
            .contentMargins(.top, 4, for: .scrollContent)
            .environment(\.defaultMinListRowHeight, 44)
            .disabled(!isLive)
            .navigationTitle("Select model")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        dismiss()
                    } label: {
                        ToolbarIcon(systemName: "xmark")
                    }
                    .accessibilityLabel("Close")
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    private func modelRow(_ o: SessionConfigValue, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: "cpu")
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(width: 24)
                VStack(alignment: .leading, spacing: 1) {
                    Text(o.name)
                        .foregroundStyle(.primary)
                    if let d = o.description, !d.isEmpty {
                        Text(d)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 8)
                if selected {
                    Image(systemName: "checkmark")
                        .font(.body.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func set(_ option: SessionConfigOption, _ value: String) {
        UISelectionFeedbackGenerator().selectionChanged()
        Task {
            do {
                try await model.setConfig(sessionId: sessionId, configId: option.id, value: value)
                error = nil
            } catch {
                self.error = userMessage(for: error)
            }
        }
    }
}

/// A stepped slider over an option's values: one stop per value with a
/// small dot, a white knob, the part before it filled. Sends the value
/// once, when the finger lifts.
struct EffortSlider: View {
    let option: SessionConfigOption
    var onCommit: (String) -> Void
    @Environment(\.isEnabled) private var isEnabled
    /// The stop under the finger while dragging.
    @State private var dragIndex: Int?

    private let height: CGFloat = 30
    private let inset: CGFloat = 2

    private var values: [SessionConfigValue] { option.options }
    private var currentIndex: Int { values.firstIndex { $0.value == option.currentValue } ?? 0 }
    private var index: Int { dragIndex ?? currentIndex }

    var body: some View {
        GeometryReader { geo in
            let knob = height - inset * 2
            let first = inset + knob / 2
            let last = geo.size.width - inset - knob / 2
            let count = max(values.count, 1)
            let step = count > 1 ? (last - first) / CGFloat(count - 1) : 0
            let x = first + step * CGFloat(index)
            ZStack(alignment: .leading) {
                Capsule().fill(Color(uiColor: .tertiarySystemFill))
                Capsule()
                    .fill(Color(uiColor: .systemGray2))
                    .frame(width: x + knob / 2 + inset)
                ForEach(values.indices, id: \.self) { i in
                    Circle()
                        .fill(Color.white.opacity(i <= index ? 0.55 : 0.28))
                        .frame(width: 5, height: 5)
                        .position(x: first + step * CGFloat(i), y: height / 2)
                }
                Circle()
                    .fill(Color.white)
                    .shadow(color: .black.opacity(0.3), radius: 3, y: 1)
                    .frame(width: knob, height: knob)
                    .position(x: x, y: height / 2)
            }
            .frame(height: height)
            .opacity(isEnabled ? 1 : 0.5)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { g in
                        guard isEnabled, step > 0 || count == 1 else { return }
                        let i = step > 0 ? Int(((g.location.x - first) / step).rounded()) : 0
                        let clamped = min(max(i, 0), count - 1)
                        if clamped != index { UISelectionFeedbackGenerator().selectionChanged() }
                        withAnimation(.snappy(duration: 0.15)) { dragIndex = clamped }
                    }
                    .onEnded { _ in
                        guard let i = dragIndex else { return }
                        commit(i)
                    }
            )
            .animation(.snappy(duration: 0.2), value: index)
        }
        .frame(height: height)
        .onChange(of: option.currentValue) { _, _ in dragIndex = nil }
        .accessibilityElement()
        .accessibilityLabel("Effort")
        .accessibilityValue(values.indices.contains(index) ? values[index].name : option.currentName)
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: commit(min(currentIndex + 1, values.count - 1))
            case .decrement: commit(max(currentIndex - 1, 0))
            @unknown default: break
            }
        }
    }

    /// The knob stays on the new stop until the session reports it (or
    /// puts the old value back).
    private func commit(_ i: Int) {
        guard values.indices.contains(i), values[i].value != option.currentValue else {
            dragIndex = nil
            return
        }
        dragIndex = i
        onCommit(values[i].value)
    }
}
