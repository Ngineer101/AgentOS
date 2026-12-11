import SwiftUI
import UIKit

/// The inline approval card: what the agent wants to do, Deny / Approve
/// (44 pt), and the full details in a sheet.
struct ApprovalRequestRow: View {
    @EnvironmentObject private var model: AppModel
    let approval: PendingApprovalModel?
    let connector: String
    let tool: String
    var onOpen: (PendingApprovalModel) -> Void

    @State private var sending = false
    @State private var error: String?

    private var stillPending: PendingApprovalModel? {
        guard let a = approval else { return nil }
        return model.approvals.first { $0.approvalId == a.approvalId }
    }

    var body: some View {
        let pending = stillPending
        if let install = pending ?? approval, install.isInstall {
            installCard(install, pending: pending)
        } else {
            connectorCard(pending)
        }
    }

    /// An agent asking to install a tool on the computer: what, why, the
    /// exact command, and that it runs as you outside the sandbox.
    private func installCard(_ a: PendingApprovalModel, pending: PendingApprovalModel?) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: a.symbolName)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Palette.orange)
                    .frame(width: 30, height: 30)
                    .background(Palette.orange.opacity(0.18), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(a.isNetwork ? a.askTitle : a.summary ?? "Run a command on this computer?")
                        .font(.headline)
                    Text(pending == nil ? "Answered" : a.isNetwork ? "Waiting to connect from the sandbox · \(expiresText(a))" : "Runs as you, outside the sandbox · \(expiresText(a))")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            if let reason = a.reason {
                Text("“\(reason)”").font(.subheadline)
            }
            if let details = a.details {
                MarkdownView(text: details)
                    .lineLimit(8)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Color.secondary.opacity(0.3), lineWidth: 0.5))
            }
            if let command = a.command {
                Text("$ \(command)")
                    .font(.footnote.monospaced())
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(Color.black.opacity(0.35), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .textSelection(.enabled)
            }
            if let pending {
                Text(a.note)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 10) {
                    Button("Deny") { answer(pending, approve: false) }
                        .buttonStyle(CapsuleButtonStyle(fill: Color.white.opacity(0.1), foreground: Palette.red))
                    Button(a.approveLabel) { answer(pending, approve: true) }
                        .buttonStyle(CapsuleButtonStyle(fill: .accentColor))
                }
                .disabled(sending || model.queuedAnswers[pending.approvalId] != nil)
                if let queued = model.queuedAnswers[pending.approvalId] {
                    Label(queued ? "Approved · sends when connected" : "Denied · sends when connected", systemImage: "clock")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if let error {
                    Text(error).font(.footnote).foregroundStyle(Palette.red)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .strokeBorder(Palette.orange.opacity(pending == nil ? 0 : 0.6), lineWidth: 0.75)
        )
    }

    private func expiresText(_ a: PendingApprovalModel) -> String {
        "expires " + dateFromMillis(a.expiresAt).formatted(.relative(presentation: .numeric, unitsStyle: .abbreviated))
    }

    private func connectorCard(_ pending: PendingApprovalModel?) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                ConnectorIcon(id: approval?.connectorId, name: connector, size: 30)
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(Self.humanize(tool)) on \(connector)?")
                        .font(.headline)
                    Text(detailLine(pending))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            if let preview = approval.flatMap({ Self.preview($0.arguments) }) {
                Text(preview)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
            }
            if let pending {
                HStack(spacing: 10) {
                    Button("Deny") { answer(pending, approve: false) }
                        .buttonStyle(CapsuleButtonStyle(fill: Color.white.opacity(0.1), foreground: Palette.red))
                    Button("Approve") { answer(pending, approve: true) }
                        .buttonStyle(CapsuleButtonStyle(fill: .accentColor))
                }
                .disabled(sending || model.queuedAnswers[pending.approvalId] != nil)
                if let queued = model.queuedAnswers[pending.approvalId] {
                    Label(queued ? "Approved · sends when connected" : "Denied · sends when connected", systemImage: "clock")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if let error {
                    Text(error).font(.footnote).foregroundStyle(Palette.red)
                }
                Button("Show Details") { onOpen(pending) }
                    .font(.footnote)
                    .frame(maxWidth: .infinity)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.cell, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .strokeBorder(Palette.orange.opacity(pending == nil ? 0 : 0.6), lineWidth: 0.75)
        )
    }

    private func detailLine(_ pending: PendingApprovalModel?) -> String {
        guard let pending else { return "\(tool) · answered" }
        let expires = dateFromMillis(pending.expiresAt)
            .formatted(.relative(presentation: .numeric, unitsStyle: .abbreviated))
        return "\(tool) · expires \(expires)"
    }

    private func answer(_ a: PendingApprovalModel, approve: Bool) {
        sending = true
        error = nil
        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        Task {
            do {
                try await model.respond(a.approvalId, approve: approve)
            } catch {
                self.error = userMessage(for: error)
                await model.refreshApprovals()
            }
            sending = false
        }
    }

    /// "create_issue" → "Create issue".
    static func humanize(_ tool: String) -> String {
        let words = tool.replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ")
        return words.prefix(1).uppercased() + words.dropFirst()
    }

    /// A one-line gist of the arguments: “title” in owner/repo, or the first
    /// short text argument.
    static func preview(_ args: JSONValue) -> String? {
        guard case let .object(o) = args else { return nil }
        let place: String? = o["repo"]?.string.map { repo in
            if let owner = o["owner"]?.string, !repo.contains("/") { return "\(owner)/\(repo)" }
            return repo
        }
        let main = ["title", "name", "subject", "message", "query", "text"]
            .lazy.compactMap { o[$0]?.string }.first
            ?? o.keys.sorted().lazy.compactMap { o[$0]?.string }.first { $0.count <= 120 }
        guard let main else { return place.map { "in \($0)" } }
        return "“\(main)”" + (place.map { " in \($0)" } ?? "")
    }
}
