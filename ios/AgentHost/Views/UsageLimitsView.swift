import SwiftUI

/// Usage Limits: a plain grouped list. One section per login that reports
/// limits (Claude, Codex, Antigravity), one row per limit, and one section at
/// the end with the tokens the host recorded for every agent. Each login
/// fills in when its own answer arrives (`usage.quota_changed`).
struct UsageLimitsView: View {
    @EnvironmentObject private var model: AppModel
    @State private var signInTarget: AgentLoginTarget?
    @State private var refreshHaptic = 0

    var body: some View {
        TimelineView(.periodic(from: .now, by: 30)) { timeline in
            content(now: timeline.date)
        }
        .navigationTitle("Usage Limits")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable {
            await model.refreshUsageQuotas(force: true)
            refreshHaptic += 1
        }
        .sensoryFeedback(.impact(weight: .light), trigger: refreshHaptic)
        .task {
            if model.usageQuotas == nil {
                await model.refreshUsageQuotas(force: false)
            }
        }
        .sheet(item: $signInTarget, onDismiss: {
            Task { await model.refreshUsageQuotas(force: true) }
        }) { target in
            AgentSignInView(target: target)
                .environmentObject(model)
        }
    }

    @ViewBuilder
    private func content(now: Date) -> some View {
        if let report = model.usageQuotas {
            if report.providers.isEmpty {
                ContentUnavailableView {
                    Label("No Limits to Show", systemImage: "gauge.with.dots.needle.0percent")
                } description: {
                    Text("Sign in to Claude, Codex or Antigravity on \(model.hostName) to see your limits here.")
                }
            } else {
                list(report, now: now)
            }
        } else if let error = model.usageQuotasError {
            ContentUnavailableView {
                Label("Couldn’t Load Limits", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error)
            } actions: {
                Button("Try Again") {
                    Task { await model.refreshUsageQuotas(force: true) }
                }
            }
        } else {
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func list(_ report: UsageQuotasReportModel, now: Date) -> some View {
        // Cursor and OpenCode report no limits: they only appear under Tokens.
        let limited = report.providers.filter { $0.source != .localUsage }
        return List {
            ForEach(limited) { provider in
                ProviderLimitsSection(
                    provider: provider,
                    hostName: model.hostName,
                    now: now,
                    // No spinner for an answer a lost connection cannot bring.
                    refreshing: provider.refreshing && model.link.isOnline,
                    signIn: signInAction(for: provider)
                )
            }
            tokensSection(report, now: now)
        }
        .listStyle(.insetGrouped)
    }

    /// Opens the sign-in sheet, when this login was refused and can be signed
    /// in from the phone.
    private func signInAction(for provider: ProviderQuotaModel) -> (() -> Void)? {
        guard provider.needsSignIn,
              model.canSignIn(agent: provider.agent, profileId: provider.profileId) else { return nil }
        let label = model.hostInfo?.agents.first { $0.agent == provider.agent && $0.id == provider.id }?.label
            ?? provider.displayName
        let target = AgentLoginTarget(agent: provider.agent, profileId: provider.id, label: label)
        return { signInTarget = target }
    }

    // MARK: Tokens

    private func tokensSection(_ report: UsageQuotasReportModel, now: Date) -> some View {
        Section {
            ForEach(report.providers) { provider in
                TokensRow(provider: provider)
            }
        } header: {
            HStack {
                Text("Tokens on \(model.hostName)")
                Spacer(minLength: 8)
                Text("24 h · 7 days")
            }
        } footer: {
            Text(tokensFooter(report, now: now))
        }
    }

    private func tokensFooter(_ report: UsageQuotasReportModel, now: Date) -> String {
        var parts: [String] = []
        let unlimited = report.providers.filter { $0.source == .localUsage }.map(quotaProviderName)
        if !unlimited.isEmpty {
            parts.append("\(ListFormatter.localizedString(byJoining: unlimited)) \(unlimited.count == 1 ? "doesn’t" : "don’t") report limits.")
        }
        if let error = model.usageQuotasError {
            parts.append("Couldn’t refresh: \(error)")
        }
        if report.fetchedAt > 0 {
            parts.append("Updated \(quotaAge(report.fetchedAt, now: now)), read on \(model.hostName). Your logins never leave it.")
        }
        return parts.joined(separator: " ")
    }
}

// MARK: - One login

private struct ProviderLimitsSection: View {
    let provider: ProviderQuotaModel
    let hostName: String
    let now: Date
    let refreshing: Bool
    let signIn: (() -> Void)?

    var body: some View {
        Section {
            ForEach(provider.windows) { window in
                LimitRow(window: window, now: now)
            }
            if let credits = provider.credits, credits.enabled {
                LabeledContent("Extra usage", value: creditsText(credits))
                    .monospacedDigit()
            }
            if let signIn {
                Button("Sign In to \(quotaProviderName(provider))", action: signIn)
            } else if provider.windows.isEmpty {
                if refreshing {
                    // The shape of a limit while the first answer is on its way.
                    LimitRow(
                        window: QuotaWindowModel(id: "placeholder", label: "5-hour", windowMinutes: 300, usedPct: 40, resetsAt: nil),
                        now: now
                    )
                    .redacted(reason: .placeholder)
                    .accessibilityHidden(true)
                } else {
                    Text("No limits to show")
                        .foregroundStyle(.secondary)
                }
            }
        } header: {
            HStack {
                Text(title)
                Spacer(minLength: 8)
                if refreshing {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel("Refreshing")
                } else if let plan = provider.plan, !plan.isEmpty {
                    Text(plan)
                }
            }
        } footer: {
            if let footer {
                Text(footer)
            }
        }
    }

    private var title: String {
        let name = quotaProviderName(provider)
        if let profile = provider.profileName, !profile.isEmpty {
            return "\(name) · \(profile)"
        }
        return name
    }

    /// One plain sentence when something is not as it should be.
    private var footer: String? {
        let name = quotaProviderName(provider)
        if provider.needsSignIn {
            return "The \(name) login on \(hostName) has expired."
        }
        let age = quotaAge(provider.fetchedAt, now: now)
        if let error = provider.error, !error.isEmpty {
            let sentence = error.hasSuffix(".") ? String(error.dropLast()) : error
            if provider.windows.isEmpty {
                return "\(sentence)."
            }
            return provider.source == .localLog
                ? "\(sentence). Showing what \(name) last recorded, \(age)."
                : "Couldn’t refresh: \(sentence). Showing the limits from \(age)."
        }
        if provider.source == .localLog {
            return "From \(name)’s own session log, \(age)."
        }
        if provider.stale, !provider.windows.isEmpty {
            return "Showing the limits from \(age)."
        }
        return nil
    }

    private func creditsText(_ c: QuotaCreditsModel) -> String {
        if let used = c.usedUsd, let limit = c.limitUsd {
            return "\(formatUsd(used)) of \(formatUsd(limit))"
        }
        if let remaining = c.remainingUsd {
            return "\(formatUsd(remaining)) left"
        }
        if let pct = c.usedPct {
            return "\(Int(pct.rounded()))%"
        }
        return "On"
    }
}

// MARK: - One limit

private struct LimitRow: View {
    let window: QuotaWindowModel
    let now: Date

    var body: some View {
        let used = window.clampedUsedPct
        let color = limitColor(usedPct: used)
        VStack(alignment: .leading, spacing: 7) {
            HStack(alignment: .firstTextBaseline) {
                Text(title)
                Spacer(minLength: 8)
                Text("\(Int(used.rounded()))%")
                    .monospacedDigit()
                    .foregroundStyle(color ?? Color.primary)
                    .contentTransition(.numericText())
            }
            ProgressView(value: used, total: 100)
                .tint(color)
            Text(caption)
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(title), \(Int(used.rounded())) percent used, \(caption)")
    }

    /// The model group when the limit is for one ("Opus", "Gemini"), else the
    /// window itself ("5 hours", "Week").
    private var title: String {
        if let group = window.group, !group.isEmpty { return group }
        return windowName(window)
    }

    private var caption: String {
        let reset = resetText(for: window, now: now)
        guard let group = window.group, !group.isEmpty else { return reset }
        return "\(windowName(window)) · \(reset.prefix(1).lowercased())\(reset.dropFirst())"
    }
}

// MARK: - Tokens of one agent

private struct TokensRow: View {
    let provider: ProviderQuotaModel

    var body: some View {
        let local = provider.local
        HStack {
            VStack(alignment: .leading, spacing: 1) {
                Text(name)
                // What it cost, where the agent is paid for by use.
                if local.billing != .subEquiv, local.weeklyCostUsd >= 0.005 {
                    Text("\(formatUsd(local.dailyCostUsd)) · \(formatUsd(local.weeklyCostUsd))")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 8)
            Text("\(formatCompactTokens(local.dailyTokens)) · \(formatCompactTokens(local.weeklyTokens))")
                .foregroundStyle(.secondary)
        }
        .monospacedDigit()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(name), \(formatCompactTokens(local.dailyTokens)) tokens in 24 hours, \(formatCompactTokens(local.weeklyTokens)) in 7 days")
    }

    private var name: String {
        let name = quotaProviderName(provider)
        if let profile = provider.profileName, !profile.isEmpty {
            return "\(name) · \(profile)"
        }
        return name
    }
}

// MARK: - Words and colours

/// "Claude", not "Claude Code": the section is about the account.
private func quotaProviderName(_ provider: ProviderQuotaModel) -> String {
    switch provider.agent {
    case "claude": return "Claude"
    case "codex": return "Codex"
    case "antigravity", "gemini": return "Antigravity"
    case "opencode": return "OpenCode"
    case "cursor": return "Cursor"
    default: return provider.displayName
    }
}

/// The tint, until a limit is close: orange from 75%, red from 90%.
private func limitColor(usedPct: Double) -> Color? {
    if usedPct >= 90 { return Palette.red }
    if usedPct >= 75 { return Palette.orange }
    return nil
}

private func windowName(_ window: QuotaWindowModel) -> String {
    switch window.windowMinutes {
    case 300: return "5 hours"
    case 1_440: return "Day"
    case 10_080: return "Week"
    default: return window.label
    }
}

/// "2 minutes ago", "just now".
private func quotaAge(_ ms: Int64, now: Date) -> String {
    let date = dateFromMillis(ms)
    if now.timeIntervalSince(date) < 60 { return "just now" }
    let f = RelativeDateTimeFormatter()
    f.unitsStyle = .full
    return f.localizedString(for: date, relativeTo: now)
}

/// "Resets in 2 h 14 min" within a day, else "Resets Thursday at 09:00".
func resetText(for window: QuotaWindowModel, now: Date) -> String {
    guard let ms = window.resetsAt else {
        return window.clampedUsedPct < 0.5 ? "Starts with your next message" : "Reset time unknown"
    }
    let target = dateFromMillis(ms)
    let remaining = target.timeIntervalSince(now)
    if remaining <= 0 {
        return "Resets soon"
    }
    let totalMinutes = Int(remaining / 60)
    if totalMinutes >= 24 * 60 {
        let day = target.formatted(.dateTime.weekday(.wide))
        let time = target.formatted(.dateTime.hour().minute())
        return "Resets \(day) at \(time)"
    }
    let hours = totalMinutes / 60
    let mins = totalMinutes % 60
    if hours >= 1 {
        return "Resets in \(hours) h \(mins) min"
    }
    return "Resets in \(max(1, mins)) min"
}

func formatCompactTokens(_ tokens: UInt64) -> String {
    let n = Double(tokens)
    if n >= 1_000_000_000 {
        return String(format: "%.1fB", n / 1_000_000_000)
    }
    if n >= 1_000_000 {
        return String(format: "%.1fM", n / 1_000_000)
    }
    if n >= 1_000 {
        return n >= 100_000
            ? String(format: "%.0fK", n / 1_000)
            : String(format: "%.1fK", n / 1_000)
    }
    return "\(tokens)"
}

private func formatUsd(_ usd: Double) -> String {
    if usd >= 100 {
        return String(format: "$%.0f", usd)
    }
    return String(format: "$%.2f", usd)
}
