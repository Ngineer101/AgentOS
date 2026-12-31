import Foundation

/// Signed host release updates (protocol 38): check versions, inspect active
/// work, and trigger a verified Ed25519-signed host update from this iPhone.
extension AppModel {
    var hostSupportsUpdate: Bool {
        (hostProtocolVersion ?? hostInfo?.protocolVersion ?? 0) >= RPC.hostUpdateProtocolVersion
    }

    func refreshHostUpdateStatus() async {
        guard hostSupportsUpdate else {
            hostUpdateStatus = nil
            return
        }
        #if DEBUG
        if isDemo { return }
        #endif
        if let st: HostUpdateStatusModel = try? await call(RPC.hostUpdateStatus, [:]) {
            hostUpdateStatus = st
        }
    }

    @discardableResult
    func checkForHostUpdate() async throws -> HostUpdateStatusModel {
        let st: HostUpdateStatusModel = try await call(RPC.hostUpdateCheck, [:])
        hostUpdateStatus = st
        return st
    }

    @discardableResult
    func applyHostUpdate() async throws -> HostUpdateStatusModel {
        let st: HostUpdateStatusModel = try await call(RPC.hostUpdateApply, [:])
        hostUpdateStatus = st
        return st
    }

    func applyHostUpdateChanged(_ data: Data) {
        if let st = try? JSONDecoder().decode(HostUpdateStatusModel.self, from: data) {
            hostUpdateStatus = st
        }
    }
}
