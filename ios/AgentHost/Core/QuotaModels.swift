import Foundation

// Provider quota & rolling usage limits (`usage.quotas`, protocol 32).
// Mirrors `crates/proto/src/usage.rs`.

extension RPC {
    static let usageQuotas = "usage.quotas"
    /// Hosts on this protocol version or newer report provider quota limits.
    static let usageQuotasProtocolVersion: UInt32 = 32
    /// One login's limits arrived after a progressive `usage.quotas` call.
    /// Params are a `ProviderQuotaModel`.
    static let nUsageQuotaChanged = "usage.quota_changed"
    /// Hosts on this protocol version or newer answer `usage.quotas` at once
    /// when asked with `progressive` and send each login as it arrives.
    static let usageQuotasProgressiveProtocolVersion: UInt32 = 34
}

enum QuotaSourceKind: String, Codable, Hashable {
    case live
    case localLog = "local_log"
    case localUsage = "local_usage"
    case unavailable

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = QuotaSourceKind(rawValue: raw) ?? .unavailable
    }
}

enum QuotaBillingKind: String, Codable, Hashable {
    case apiExact = "api_exact"
    case apiCalc = "api_calc"
    case subEquiv = "sub_equiv"

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = QuotaBillingKind(rawValue: raw) ?? .subEquiv
    }
}

struct QuotaWindowModel: Codable, Identifiable, Hashable {
    var id: String
    var label: String
    var group: String? = nil
    var windowMinutes: UInt32? = nil
    var usedPct: Double
    var resetsAt: Int64? = nil

    var clampedUsedPct: Double {
        min(max(usedPct, 0), 100)
    }

    var remainingPct: Double {
        max(0, 100 - clampedUsedPct)
    }

    /// True for short-term rolling windows (<= 24 hours).
    var isShortTerm: Bool {
        if let m = windowMinutes { return m <= 1_500 }
        let l = label.lowercased()
        return l.contains("hour") || l.contains("daily") || l.contains("session")
    }

    enum CodingKeys: String, CodingKey {
        case id, label, group
        case windowMinutes = "window_minutes"
        case usedPct = "used_pct"
        case resetsAt = "resets_at"
    }
}

struct QuotaCreditsModel: Codable, Hashable {
    var enabled: Bool
    var usedUsd: Double? = nil
    var limitUsd: Double? = nil
    var remainingUsd: Double? = nil
    var usedPct: Double? = nil
    var resetsAt: Int64? = nil

    enum CodingKeys: String, CodingKey {
        case enabled
        case usedUsd = "used_usd"
        case limitUsd = "limit_usd"
        case remainingUsd = "remaining_usd"
        case usedPct = "used_pct"
        case resetsAt = "resets_at"
    }
}

struct LocalQuotaActivityModel: Codable, Hashable {
    var dailyTokens: UInt64 = 0
    var weeklyTokens: UInt64 = 0
    var dailyCostUsd: Double = 0
    var weeklyCostUsd: Double = 0
    var billing: QuotaBillingKind = .subEquiv

    init(
        dailyTokens: UInt64 = 0,
        weeklyTokens: UInt64 = 0,
        dailyCostUsd: Double = 0,
        weeklyCostUsd: Double = 0,
        billing: QuotaBillingKind = .subEquiv
    ) {
        self.dailyTokens = dailyTokens
        self.weeklyTokens = weeklyTokens
        self.dailyCostUsd = dailyCostUsd
        self.weeklyCostUsd = weeklyCostUsd
        self.billing = billing
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        dailyTokens = try c.decodeIfPresent(UInt64.self, forKey: .dailyTokens) ?? 0
        weeklyTokens = try c.decodeIfPresent(UInt64.self, forKey: .weeklyTokens) ?? 0
        dailyCostUsd = try c.decodeIfPresent(Double.self, forKey: .dailyCostUsd) ?? 0
        weeklyCostUsd = try c.decodeIfPresent(Double.self, forKey: .weeklyCostUsd) ?? 0
        billing = try c.decodeIfPresent(QuotaBillingKind.self, forKey: .billing) ?? .subEquiv
    }

    enum CodingKeys: String, CodingKey {
        case dailyTokens = "daily_tokens"
        case weeklyTokens = "weekly_tokens"
        case dailyCostUsd = "daily_cost_usd"
        case weeklyCostUsd = "weekly_cost_usd"
        case billing
    }
}

struct ProviderQuotaModel: Codable, Identifiable, Hashable {
    var id: String
    var agent: String
    var displayName: String
    var profileId: String? = nil
    var profileName: String? = nil
    var plan: String? = nil
    var source: QuotaSourceKind = .unavailable
    var stale: Bool = false
    var windows: [QuotaWindowModel] = []
    var credits: QuotaCreditsModel? = nil
    var local: LocalQuotaActivityModel = LocalQuotaActivityModel()
    var fetchedAt: Int64
    var error: String? = nil
    /// The host is reading this login's numbers now; `usage.quota_changed`
    /// follows (protocol 34).
    var refreshing: Bool = false
    /// The provider refused the stored login: signing in again is the fix.
    var needsSignIn: Bool = false

    /// Highest utilization across all windows for this provider, if any.
    var peakUsedPct: Double? {
        windows.map(\.clampedUsedPct).max()
    }

    init(
        id: String,
        agent: String,
        displayName: String,
        profileId: String? = nil,
        profileName: String? = nil,
        plan: String? = nil,
        source: QuotaSourceKind = .unavailable,
        stale: Bool = false,
        windows: [QuotaWindowModel] = [],
        credits: QuotaCreditsModel? = nil,
        local: LocalQuotaActivityModel = LocalQuotaActivityModel(),
        fetchedAt: Int64,
        error: String? = nil,
        refreshing: Bool = false,
        needsSignIn: Bool = false
    ) {
        self.id = id
        self.agent = agent
        self.displayName = displayName
        self.profileId = profileId
        self.profileName = profileName
        self.plan = plan
        self.source = source
        self.stale = stale
        self.windows = windows
        self.credits = credits
        self.local = local
        self.fetchedAt = fetchedAt
        self.error = error
        self.refreshing = refreshing
        self.needsSignIn = needsSignIn
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        agent = try c.decode(String.self, forKey: .agent)
        displayName = try c.decode(String.self, forKey: .displayName)
        profileId = try c.decodeIfPresent(String.self, forKey: .profileId)
        profileName = try c.decodeIfPresent(String.self, forKey: .profileName)
        plan = try c.decodeIfPresent(String.self, forKey: .plan)
        source = try c.decodeIfPresent(QuotaSourceKind.self, forKey: .source) ?? .unavailable
        stale = try c.decodeIfPresent(Bool.self, forKey: .stale) ?? false
        windows = try c.decodeIfPresent([QuotaWindowModel].self, forKey: .windows) ?? []
        credits = try c.decodeIfPresent(QuotaCreditsModel.self, forKey: .credits)
        local = try c.decodeIfPresent(LocalQuotaActivityModel.self, forKey: .local) ?? LocalQuotaActivityModel()
        fetchedAt = try c.decode(Int64.self, forKey: .fetchedAt)
        error = try c.decodeIfPresent(String.self, forKey: .error)
        refreshing = try c.decodeIfPresent(Bool.self, forKey: .refreshing) ?? false
        needsSignIn = try c.decodeIfPresent(Bool.self, forKey: .needsSignIn) ?? false
    }

    enum CodingKeys: String, CodingKey {
        case id, agent, plan, source, stale, windows, credits, local, error, refreshing
        case needsSignIn = "needs_sign_in"
        case displayName = "display_name"
        case profileId = "profile_id"
        case profileName = "profile_name"
        case fetchedAt = "fetched_at"
    }
}

struct UsageQuotasReportModel: Codable, Hashable {
    var providers: [ProviderQuotaModel] = []
    var fetchedAt: Int64 = 0
    var cached: Bool = false

    init(providers: [ProviderQuotaModel] = [], fetchedAt: Int64 = 0, cached: Bool = false) {
        self.providers = providers
        self.fetchedAt = fetchedAt
        self.cached = cached
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        providers = try c.decodeIfPresent([ProviderQuotaModel].self, forKey: .providers) ?? []
        fetchedAt = try c.decodeIfPresent(Int64.self, forKey: .fetchedAt) ?? 0
        cached = try c.decodeIfPresent(Bool.self, forKey: .cached) ?? false
    }

    enum CodingKeys: String, CodingKey {
        case providers, cached
        case fetchedAt = "fetched_at"
    }
}
