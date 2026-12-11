import Foundation

/// Provider quota and usage limits (`usage.quotas`, protocol 32).
extension AppModel {
    var hostSupportsUsageQuotas: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.usageQuotasProtocolVersion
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
        defer { usageQuotasLoading = false }
        do {
            let report: UsageQuotasReportModel = try await call(
                RPC.usageQuotas,
                ["force": force]
            )
            usageQuotas = report
            usageQuotasError = nil
        } catch {
            usageQuotasError = userMessage(for: error)
        }
    }
}
