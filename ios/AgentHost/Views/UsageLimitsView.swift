import SwiftUI

/// Mobile-only Usage Limits screen: live 5-hour/daily and weekly quota windows
/// across each logged-in provider on the host (Claude, Codex, Antigravity /
/// Gemini, plus local 24h & 7d activity for every agent).
struct UsageLimitsView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Display percentages as remaining capacity ("63% left") vs consumed ("37% used").
    @AppStorage("usageLimitsShowRemaining") private var showRemaining = false
    @State private var refreshHaptic = 0

    var body: some View {
        TimelineView(.periodic(from: .now, by: 30)) { timeline in
            ScrollView {
                LazyVStack(spacing: 14) {
                    if let error = model.usageQuotasError, model.usageQuotas == nil {
                        errorCard(error)
                    } else if model.usageQuotas == nil && model.usageQuotasLoading {
                        skeletonCards
                    } else if let report = model.usageQuotas {
                        if report.providers.isEmpty {
                            emptyState
                        } else {
                            overviewBanner(report, now: timeline.date)
                            if let error = model.usageQuotasError {
                                inlineWarningBanner(error)
                            }
                            ForEach(report.providers) { provider in
                                ProviderQuotaCard(
                                    provider: provider,
                                    showRemaining: showRemaining,
                                    now: timeline.date
                                )
                            }
                            footerMeta(report, now: timeline.date)
                        }
                    } else {
                        emptyState
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 10)
                .padding(.bottom, 28)
            }
            .background(Color(uiColor: .systemGroupedBackground))
        }
        .navigationTitle("Usage Limits")
        .navigationBarTitleDisplayMode(.large)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    withAnimation(reduceMotion ? .none : .snappy(duration: 0.25)) {
                        showRemaining.toggle()
                    }
                } label: {
                    Text(showRemaining ? "Left" : "Used")
                        .font(.subheadline.weight(.medium))
                        .monospacedDigit()
                }
                .accessibilityLabel(showRemaining ? "Showing remaining quota" : "Showing used quota")
                .accessibilityHint("Switches between percentage used and percentage remaining")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    Task {
                        await model.refreshUsageQuotas(force: true)
                        refreshHaptic += 1
                    }
                } label: {
                    if model.usageQuotasLoading {
                        ProgressView()
                            .controlSize(.small)
                    } else {
                        ToolbarIcon(systemName: "arrow.clockwise")
                    }
                }
                .disabled(model.usageQuotasLoading || !model.link.isOnline)
                .accessibilityLabel("Refresh limits")
            }
        }
        .refreshable {
            await model.refreshUsageQuotas(force: true)
            refreshHaptic += 1
        }
        .sensoryFeedback(.selection, trigger: showRemaining)
        .sensoryFeedback(.impact(weight: .light), trigger: refreshHaptic)
        .task {
            if model.usageQuotas == nil {
                await model.refreshUsageQuotas(force: false)
            }
        }
    }

    // MARK: - Top Overview Strip

    private func overviewBanner(_ report: UsageQuotasReportModel, now: Date) -> some View {
        let peak = report.providers.compactMap(\.peakUsedPct).max()
        let totalDailyTokens = report.providers.reduce(UInt64(0)) { $0 &+ $1.local.dailyTokens }
        let totalWeeklyTokens = report.providers.reduce(UInt64(0)) { $0 &+ $1.local.weeklyTokens }
        let status = overviewStatus(peak: peak)

        return HStack(spacing: 12) {
            ZStack {
                Circle()
                    .fill(status.color.opacity(0.16))
                    .frame(width: 38, height: 38)
                Image(systemName: status.icon)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(status.color)
            }
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(status.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                Text(overviewSubtitle(report: report, totalDaily: totalDailyTokens, totalWeekly: totalWeeklyTokens, now: now))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(Palette.cell)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(Color.white.opacity(0.06), lineWidth: 0.5)
        )
        .accessibilityElement(children: .combine)
    }

    private func overviewStatus(peak: Double?) -> (icon: String, color: Color, title: String) {
        guard let peak else {
            return ("chart.bar.fill", .blue, "Host Activity Overview")
        }
        if peak >= 90 {
            return ("exclamationmark.triangle.fill", Palette.red, "Approaching a provider limit")
        }
        if peak >= 75 {
            return ("gauge.with.dots.needle.67percent", Palette.orange, "Elevated quota usage")
        }
        return ("checkmark.circle.fill", Palette.green, "All limits healthy")
    }

    private func overviewSubtitle(
        report: UsageQuotasReportModel,
        totalDaily: UInt64,
        totalWeekly: UInt64,
        now: Date
    ) -> String {
        var parts: [String] = []
        let liveCount = report.providers.filter { !$0.windows.isEmpty }.count
        if liveCount > 0 {
            parts.append(liveCount == 1 ? "1 live quota" : "\(liveCount) live quotas")
        }
        if totalDaily > 0 || totalWeekly > 0 {
            parts.append("Host: \(formatCompactTokens(totalDaily)) 24h · \(formatCompactTokens(totalWeekly)) 7d")
        } else if report.fetchedAt > 0 {
            parts.append("Updated \(shortAge(report.fetchedAt, now: now))")
        }
        return parts.isEmpty ? "Pull down to refresh" : parts.joined(separator: " · ")
    }

    // MARK: - States & Chrome

    private var emptyState: some View {
        ContentUnavailableView {
            Label("No Active Providers", systemImage: "gauge.with.dots.needle.0percent")
        } description: {
            Text("Sign in to Claude, Codex, or Antigravity on \(model.hostName) to track daily and weekly limits here.")
        }
        .padding(.top, 60)
    }

    private func errorCard(_ message: String) -> some View {
        VStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.title2)
                .foregroundStyle(Palette.orange)
            Text("Couldn't Load Limits")
                .font(.headline)
            Text(message)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
            Button("Try Again") {
                Task { await model.refreshUsageQuotas(force: true) }
            }
            .buttonStyle(.bordered)
            .buttonBorderShape(.capsule)
            .padding(.top, 4)
        }
        .padding(24)
        .frame(maxWidth: .infinity)
        .background(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .fill(Palette.cell)
        )
        .padding(.top, 20)
    }

    private func inlineWarningBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(Palette.orange)
            Text(message)
                .font(.caption)
                .foregroundStyle(.secondary)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Palette.orange.opacity(0.12))
        )
    }

    private var skeletonCards: some View {
        VStack(spacing: 14) {
            ForEach(0..<3, id: \.self) { _ in
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 10) {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .fill(Color.white.opacity(0.08))
                            .frame(width: 32, height: 32)
                        VStack(alignment: .leading, spacing: 5) {
                            RoundedRectangle(cornerRadius: 4)
                                .fill(Color.white.opacity(0.10))
                                .frame(width: 110, height: 13)
                            RoundedRectangle(cornerRadius: 4)
                                .fill(Color.white.opacity(0.06))
                                .frame(width: 72, height: 10)
                        }
                        Spacer()
                    }
                    ForEach(0..<2, id: \.self) { _ in
                        VStack(alignment: .leading, spacing: 6) {
                            RoundedRectangle(cornerRadius: 4)
                                .fill(Color.white.opacity(0.08))
                                .frame(width: 80, height: 11)
                            Capsule()
                                .fill(Color.white.opacity(0.07))
                                .frame(height: 8)
                        }
                    }
                }
                .padding(16)
                .background(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .fill(Palette.cell)
                )
            }
        }
        .redacted(reason: .placeholder)
    }

    private func footerMeta(_ report: UsageQuotasReportModel, now: Date) -> some View {
        VStack(spacing: 4) {
            if report.fetchedAt > 0 {
                let age = shortAge(report.fetchedAt, now: now)
                let note = report.cached ? "Updated \(age) (cached) · Pull to refresh" : "Updated \(age)"
                Text(note)
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            }
            Text("Quotas are queried directly from \(model.hostName). Provider credentials never leave your computer.")
                .font(.caption2)
                .foregroundStyle(.quaternary)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 16)
        }
        .padding(.top, 6)
    }
}

// MARK: - Provider Quota Card

private struct ProviderQuotaCard: View {
    let provider: ProviderQuotaModel
    let showRemaining: Bool
    let now: Date

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header

            if !provider.windows.isEmpty {
                windowsBody
            } else if provider.source == .localUsage {
                localUsageTiles
            }

            if let credits = provider.credits, credits.enabled {
                creditsRow(credits)
            }

            if let error = provider.error, !error.isEmpty {
                errorNote(error)
            }

            if !provider.windows.isEmpty && (provider.local.dailyTokens > 0 || provider.local.weeklyTokens > 0) {
                localActivityFootnote
            }
        }
        .padding(16)
        .background(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .fill(Palette.cell)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(borderColor, lineWidth: 0.5)
        )
    }

    private var borderColor: Color {
        if let peak = provider.peakUsedPct, peak >= 90 {
            return Palette.red.opacity(0.35)
        }
        return Color.white.opacity(0.06)
    }

    private var header: some View {
        HStack(spacing: 11) {
            AgentBadge(agent: provider.agent, size: 32)

            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(cardTitle)
                        .font(.headline)
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if let profile = provider.profileName, !profile.isEmpty {
                        Text(profile)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Color.white.opacity(0.08), in: Capsule())
                    }
                }

                HStack(spacing: 6) {
                    if let plan = provider.plan, !plan.isEmpty {
                        Text(plan)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    if provider.plan != nil {
                        Text("·")
                            .font(.caption)
                            .foregroundStyle(.quaternary)
                    }
                    sourceBadge
                }
            }

            Spacer(minLength: 8)

            if let peak = provider.peakUsedPct {
                let displayPct = showRemaining ? max(0, 100 - peak) : peak
                VStack(alignment: .trailing, spacing: 1) {
                    Text("\(Int(displayPct.rounded()))%")
                        .font(.title3.weight(.bold).monospacedDigit())
                        .foregroundStyle(meterColor(usedPct: peak))
                        .contentTransition(.numericText())
                    Text(showRemaining ? "min left" : "peak")
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }
            }
        }
    }

    private var cardTitle: String {
        switch provider.agent {
        case "antigravity", "gemini": return "Antigravity"
        default: return provider.displayName
        }
    }

    @ViewBuilder
    private var sourceBadge: some View {
        switch provider.source {
        case .live where !provider.stale:
            HStack(spacing: 4) {
                Circle()
                    .fill(Palette.green)
                    .frame(width: 6, height: 6)
                Text("Live")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        case .live:
            HStack(spacing: 4) {
                Circle()
                    .fill(Palette.orange)
                    .frame(width: 6, height: 6)
                Text("Cached · \(shortAge(provider.fetchedAt, now: now))")
                    .font(.caption)
                    .foregroundStyle(Palette.orange)
            }
        case .localLog:
            HStack(spacing: 4) {
                Circle()
                    .fill(provider.stale ? Palette.orange : Color.blue)
                    .frame(width: 6, height: 6)
                Text("Session log · \(shortAge(provider.fetchedAt, now: now))")
                    .font(.caption)
                    .foregroundStyle(provider.stale ? Palette.orange : .secondary)
            }
        case .localUsage:
            Text("Host activity")
                .font(.caption)
                .foregroundStyle(.secondary)
        case .unavailable:
            HStack(spacing: 4) {
                Circle()
                    .fill(Palette.orange)
                    .frame(width: 6, height: 6)
                Text("Unavailable")
                    .font(.caption)
                    .foregroundStyle(Palette.orange)
            }
        }
    }

    // MARK: - Quota Window Bars

    /// Groups windows preserving order: ungrouped primary windows first, then named model groups.
    private var groupedWindows: [(group: String?, windows: [QuotaWindowModel])] {
        var result: [(group: String?, windows: [QuotaWindowModel])] = []
        for w in provider.windows {
            if let idx = result.firstIndex(where: { $0.group == w.group }) {
                result[idx].windows.append(w)
            } else {
                result.append((w.group, [w]))
            }
        }
        return result
    }

    private var windowsBody: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(Array(groupedWindows.enumerated()), id: \.offset) { idx, section in
                if idx > 0 {
                    Divider()
                        .overlay(Color.white.opacity(0.07))
                }
                VStack(alignment: .leading, spacing: 10) {
                    if let groupName = section.group, !groupName.isEmpty {
                        Text(groupName.uppercased())
                            .font(.caption2.weight(.semibold))
                            .tracking(0.6)
                            .foregroundStyle(.tertiary)
                    }
                    ForEach(section.windows) { w in
                        QuotaWindowRow(
                            window: w,
                            showRemaining: showRemaining,
                            now: now
                        )
                    }
                }
            }
        }
    }

    // MARK: - Credits / Extra Usage

    private func creditsRow(_ credits: QuotaCreditsModel) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Divider()
                .overlay(Color.white.opacity(0.07))
            HStack(alignment: .firstTextBaseline) {
                Label("Extra usage", systemImage: "sparkles")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 8)
                Text(formatCreditsText(credits))
                    .font(.caption.weight(.semibold).monospacedDigit())
                    .foregroundStyle(.primary)
            }
            if let pct = credits.usedPct {
                QuotaProgressBar(
                    fraction: min(max(pct / 100.0, 0), 1),
                    color: meterColor(usedPct: pct),
                    height: 5
                )
            }
        }
    }

    private func formatCreditsText(_ c: QuotaCreditsModel) -> String {
        if let used = c.usedUsd, let limit = c.limitUsd {
            return "\(formatUsd(used)) / \(formatUsd(limit))"
        }
        if let rem = c.remainingUsd {
            return "\(formatUsd(rem)) remaining"
        }
        if let pct = c.usedPct {
            return "\(Int(pct.rounded()))% used"
        }
        return "Enabled"
    }

    // MARK: - Local Activity Tiles (for Cursor / OpenCode / API-key Codex)

    private var localUsageTiles: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                statTile(
                    title: "Last 24 hours",
                    tokens: provider.local.dailyTokens,
                    costUsd: provider.local.dailyCostUsd,
                    billing: provider.local.billing
                )
                statTile(
                    title: "Last 7 days",
                    tokens: provider.local.weeklyTokens,
                    costUsd: provider.local.weeklyCostUsd,
                    billing: provider.local.billing
                )
            }
            Text("This provider doesn't expose rolling quota limits. Showing activity recorded by your host.")
                .font(.caption2)
                .foregroundStyle(.tertiary)
        }
    }

    private func statTile(title: String, tokens: UInt64, costUsd: Double, billing: QuotaBillingKind) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.caption2.weight(.medium))
                .foregroundStyle(.secondary)
            Text(tokens > 0 ? formatCompactTokens(tokens) : "No usage")
                .font(.subheadline.weight(.semibold).monospacedDigit())
                .foregroundStyle(tokens > 0 ? .primary : .tertiary)
            if costUsd >= 0.005 {
                let suffix = billing == .subEquiv ? " eq." : ""
                Text("\(formatUsd(costUsd))\(suffix)")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Color.white.opacity(0.04))
        )
        .accessibilityElement(children: .combine)
    }

    private var localActivityFootnote: some View {
        VStack(alignment: .leading, spacing: 8) {
            Divider()
                .overlay(Color.white.opacity(0.07))
            HStack(spacing: 6) {
                Image(systemName: "desktopcomputer")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                Text("Host: \(formatCompactTokens(provider.local.dailyTokens)) 24h · \(formatCompactTokens(provider.local.weeklyTokens)) 7d")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.tertiary)
                Spacer(minLength: 4)
                if provider.local.weeklyCostUsd >= 0.01 {
                    let prefix = provider.local.billing == .subEquiv ? "~" : ""
                    Text("\(prefix)\(formatUsd(provider.local.weeklyCostUsd)) / 7d")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.tertiary)
                }
            }
        }
    }

    private func errorNote(_ text: String) -> some View {
        HStack(alignment: .top, spacing: 7) {
            Image(systemName: "info.circle.fill")
                .font(.caption)
                .foregroundStyle(Palette.orange)
                .padding(.top, 1)
            Text(text)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Palette.orange.opacity(0.10))
        )
    }
}

// MARK: - Single Quota Window Row

private struct QuotaWindowRow: View {
    let window: QuotaWindowModel
    let showRemaining: Bool
    let now: Date

    private var displayedPct: Double {
        showRemaining ? window.remainingPct : window.clampedUsedPct
    }

    private var fillFraction: Double {
        (showRemaining ? window.remainingPct : window.clampedUsedPct) / 100.0
    }

    var body: some View {
        let color = meterColor(usedPct: window.clampedUsedPct)
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(window.label)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.primary)

                Spacer(minLength: 6)

                HStack(alignment: .firstTextBaseline, spacing: 3) {
                    Text("\(Int(displayedPct.rounded()))%")
                        .font(.subheadline.weight(.semibold).monospacedDigit())
                        .foregroundStyle(window.clampedUsedPct >= 75 ? color : .primary)
                        .contentTransition(.numericText())
                    Text(showRemaining ? "left" : "used")
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }
            }

            QuotaProgressBar(fraction: fillFraction, color: color, height: 7)

            HStack {
                Text(resetText(for: window, now: now))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilitySummary)
    }

    private var accessibilitySummary: String {
        let pct = Int(displayedPct.rounded())
        let mode = showRemaining ? "remaining" : "used"
        let prefix = window.group.map { "\($0), " } ?? ""
        return "\(prefix)\(window.label), \(pct) percent \(mode), \(resetText(for: window, now: now))"
    }
}

// MARK: - Crisp Animated Progress Bar

private struct QuotaProgressBar: View {
    let fraction: Double
    let color: Color
    var height: CGFloat = 7
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        GeometryReader { geo in
            let clamped = min(max(fraction, 0), 1)
            let fillWidth = clamped > 0 ? max(height, geo.size.width * clamped) : 0
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Color.white.opacity(0.08))
                if fillWidth > 0 {
                    Capsule()
                        .fill(
                            LinearGradient(
                                colors: [color.opacity(0.92), color],
                                startPoint: .leading,
                                endPoint: .trailing
                            )
                        )
                        .frame(width: min(fillWidth, geo.size.width))
                        .animation(
                            reduceMotion ? .none : .spring(response: 0.38, dampingFraction: 0.95),
                            value: clamped
                        )
                }
            }
        }
        .frame(height: height)
    }
}

// MARK: - Formatting & Color Helpers

private func meterColor(usedPct: Double) -> Color {
    if usedPct >= 88 { return Palette.red }
    if usedPct >= 68 { return Palette.orange }
    return Palette.green
}

func resetText(for window: QuotaWindowModel, now: Date) -> String {
    guard let ms = window.resetsAt else {
        return window.clampedUsedPct < 0.5 ? "Window starts on next request" : "Reset time unavailable"
    }
    let target = dateFromMillis(ms)
    let remaining = target.timeIntervalSince(now)
    if remaining <= 0 {
        return "Resets soon"
    }
    let totalMinutes = Int(remaining / 60)
    let days = totalMinutes / (24 * 60)
    let hours = (totalMinutes % (24 * 60)) / 60
    let mins = totalMinutes % 60

    if days >= 1 {
        let relative = hours > 0 ? "\(days)d \(hours)h" : "\(days)d"
        let formatted = target.formatted(.dateTime.weekday(.abbreviated).hour().minute())
        return "Resets in \(relative) · \(formatted)"
    }
    if hours >= 1 {
        let relative = mins > 0 ? "\(hours)h \(mins)m" : "\(hours)h"
        let formatted = target.formatted(.dateTime.hour().minute())
        return "Resets in \(relative) · \(formatted)"
    }
    let m = max(1, mins)
    return "Resets in \(m)m"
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
