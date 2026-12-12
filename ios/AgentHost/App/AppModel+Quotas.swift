import Foundation

/// Provider quota and usage limits (`usage.quotas`, protocol 32).
extension AppModel {
    var hostSupportsUsageQuotas: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.usageQuotasProtocolVersion
    }

    var hostSupportsProgressiveQuotas: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.usageQuotasProgressiveProtocolVersion
    }

    /// Highest utilization percentage across loaded providers, if any window is reported.
    var highestQuotaPressure: Double? {
        usageQuotas?.providers.compactMap(\.peakUsedPct).max()
    }

    /// Compact summary shown on the Settings → Usage Limits row.
    var usageQuotasSummary: String {
        guard let report = usageQuotas else { return "" }
        if report.providers.isEmpty { return "None" }
        if let peak = highestQuotaPressure, peak >= 80 {
            return "\(Int(peak.rounded()))% peak"
        }
        let n = report.providers.count
        return n == 1 ? "1 provider" : "\(n) providers"
    }

    func refreshUsageQuotas(force: Bool = false) async {
        guard hostSupportsUsageQuotas else {
            usageQuotas = nil
            return
        }
        if isDemo {
            usageQuotasLoading = false
            usageQuotasError = nil
            return
        }
        usageQuotasLoading = true
        usageQuotaArrivals = [:]
        defer { usageQuotasLoading = false }
        do {
            // A host on protocol 34 answers at once with what it has and
            // sends each login as `usage.quota_changed` when it arrives.
            var params: [String: Any] = ["force": force]
            if hostSupportsProgressiveQuotas { params["progressive"] = true }
            var report: UsageQuotasReportModel = try await call(RPC.usageQuotas, params)
            // An answer that overtook this reply is newer than the reply.
            for i in report.providers.indices where report.providers[i].refreshing {
                if let arrived = usageQuotaArrivals[report.providers[i].id] {
                    report.providers[i] = arrived
                }
            }
            usageQuotas = report
            usageQuotasError = nil
        } catch {
            usageQuotasError = userMessage(for: error)
            // Nothing more will arrive for this request.
            clearQuotaRefreshing()
        }
    }

    /// `usage.quota_changed`: one login's limits arrived. Ignored until the
    /// screen has loaded once (nothing to fill in).
    func applyUsageQuotaChanged(_ data: Data) {
        guard let quota = try? JSONDecoder().decode(ProviderQuotaModel.self, from: data) else { return }
        if usageQuotasLoading { usageQuotaArrivals[quota.id] = quota }
        guard var report = usageQuotas else { return }
        if let i = report.providers.firstIndex(where: { $0.id == quota.id }) {
            report.providers[i] = quota
        } else {
            report.providers.append(quota)
        }
        if !report.providers.contains(where: \.refreshing) {
            report.fetchedAt = max(report.fetchedAt, quota.fetchedAt)
            report.cached = false
        }
        usageQuotas = report
    }

    /// The link went away, or the request failed: no spinner may wait for an
    /// answer that will not come. The next connection asks again.
    func clearQuotaRefreshing() {
        guard var report = usageQuotas, report.providers.contains(where: \.refreshing) else { return }
        for i in report.providers.indices { report.providers[i].refreshing = false }
        usageQuotas = report
    }
}
