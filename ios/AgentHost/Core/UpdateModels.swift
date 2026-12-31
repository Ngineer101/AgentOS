import Foundation

/// Signed host release update methods and notification (protocol 38), matching
/// `crates/proto/src/update.rs` and `crates/proto/src/methods.rs`.
extension RPC {
    static let hostUpdateStatus = "host.update_status"
    static let hostUpdateCheck = "host.update_check"
    static let hostUpdateApply = "host.update_apply"
    static let nHostUpdateChanged = "host.update_changed"
    /// Hosts on this protocol version or newer report versions and support
    /// signed self-updates (`host.update_*`).
    static let hostUpdateProtocolVersion: UInt32 = 38
}

enum UpdatePhaseName: String, Codable, Equatable {
    case idle
    case checking
    case downloading
    case verifying
    case installing
    case restarting
    case failed

    var isBusy: Bool {
        switch self {
        case .checking, .downloading, .verifying, .installing, .restarting:
            return true
        case .idle, .failed:
            return false
        }
    }
}

struct UpdateProgressModel: Codable, Equatable {
    var downloadedBytes: UInt64
    var totalBytes: UInt64?

    enum CodingKeys: String, CodingKey {
        case downloadedBytes = "downloaded_bytes"
        case totalBytes = "total_bytes"
    }
}

struct HostUpdateStatusModel: Codable, Equatable {
    var currentVersion: String
    var latestVersion: String?
    var updateAvailable: Bool
    var releaseUrl: String?
    var canUpdate: Bool
    var cannotUpdateReason: String?
    var phase: UpdatePhaseName
    var progress: UpdateProgressModel?
    var error: String?
    var checkedAt: Int64?
    var activeSessions: UInt32
    var activeTerminals: UInt32
    var activeBrowsers: UInt32
    var cliVersion: String?
    var toolsRevision: UInt64?

    enum CodingKeys: String, CodingKey {
        case currentVersion = "current_version"
        case latestVersion = "latest_version"
        case updateAvailable = "update_available"
        case releaseUrl = "release_url"
        case canUpdate = "can_update"
        case cannotUpdateReason = "cannot_update_reason"
        case phase, progress, error
        case checkedAt = "checked_at"
        case activeSessions = "active_sessions"
        case activeTerminals = "active_terminals"
        case activeBrowsers = "active_browsers"
        case cliVersion = "cli_version"
        case toolsRevision = "tools_revision"
    }

    var activeWorkCount: UInt32 {
        activeSessions + activeTerminals + activeBrowsers
    }

    var phaseDescription: String {
        switch phase {
        case .idle:
            return "Idle"
        case .checking:
            return "Checking for updates…"
        case .downloading:
            if let p = progress, let total = p.totalBytes, total > 0 {
                let pct = Int(min(100, (p.downloadedBytes * 100) / total))
                return "Downloading… \(pct)%"
            }
            if let p = progress, p.downloadedBytes > 0 {
                return "Downloading… \(p.downloadedBytes / 1_000_000) MB"
            }
            return "Downloading…"
        case .verifying:
            return "Verifying signature…"
        case .installing:
            return "Installing…"
        case .restarting:
            return "Restarting host…"
        case .failed:
            return "Update failed"
        }
    }
}
