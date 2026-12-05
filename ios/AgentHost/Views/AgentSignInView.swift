import SwiftUI

/// Sign an agent in on the host from this iPhone (protocol 17).
///
/// The host runs the agent's own login command and hands over its sign-in
/// page. You sign in there, in Safari, with the account the host should use;
/// the page ends with a code, which you paste here and the host types into
/// the waiting command.
struct AgentSignInView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    let target: AgentLoginTarget

    /// The sign-in the host is holding open for us.
    @State private var login: AgentLoginModel?
    @State private var starting = false
    @State private var sending = false
    @State private var code = ""
    /// Why the last try didn't work (the agent's words, or the host's).
    @State private var problem: String?
    @FocusState private var codeFocused: Bool

    private var state: String { login?.state ?? AgentLoginStateName.starting }
    private var isDone: Bool { state == AgentLoginStateName.done }
    private var isChecking: Bool { sending || state == AgentLoginStateName.checking }
    private var cleanCode: String { code.trimmingCharacters(in: .whitespacesAndNewlines) }
    /// An API key from a dashboard (OpenCode) rather than a page's code.
    private var wantsKey: Bool { login?.wantsKey ?? false }

    var body: some View {
        NavigationStack {
            Group {
                if isDone {
                    ContentUnavailableView {
                        Label("Signed In", systemImage: "checkmark.circle.fill")
                    } description: {
                        Text("\(target.label) on \(model.hostName) is ready. A session that failed for want of a login stays failed: start a new one.")
                    }
                } else {
                    form
                }
            }
            .navigationTitle("Sign In")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if isDone {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { dismiss() }
                    }
                } else {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { dismiss() }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Sign In") { Task { await sendCode() } }
                            .disabled(login == nil || cleanCode.isEmpty || isChecking)
                    }
                }
            }
        }
        .task { await start() }
        .onChange(of: model.agentLogin) { _, news in apply(news) }
        .onDisappear {
            // Leaving it unfinished: the host stops waiting.
            if let l = login, !AgentLoginStateName.isFinished(l.state) {
                model.cancelAgentLogin(l.loginId)
            }
        }
    }

    private var form: some View {
        Form {
            Section {
                VStack(spacing: 8) {
                    AgentBadge(agent: target.agent, size: 56)
                    Text(target.label).font(.title2.bold())
                    Text("Sign in on this iPhone. \(model.hostName) gets the login.")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                .frame(maxWidth: .infinity)
                .listRowBackground(Color.clear)
            }

            Section {
                if let url = login?.url.flatMap(URL.init(string:)) {
                    Button {
                        openURL(url)
                    } label: {
                        Label(wantsKey ? "Open \(target.label) Dashboard" : "Open Sign-In Page", systemImage: "safari")
                    }
                    .disabled(isChecking)
                } else if starting || (login == nil && problem == nil) {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("Getting the sign-in page…").foregroundStyle(.secondary)
                    }
                } else {
                    Button("Start Again") { Task { await start() } }
                }
            } header: {
                GroupHeader(wantsKey ? "1. Create an API key" : "1. Sign in")
            } footer: {
                if login == nil, let problem {
                    Text(problem).foregroundStyle(.red)
                } else if wantsKey {
                    Text("Opens in Safari. Sign in to \(target.label), create an API key and copy it.")
                } else {
                    Text("Opens in Safari. Sign in with the account \(model.hostName) should use. The page ends with a code: copy it and come back here.")
                }
            }

            if login?.wantsCode != false {
                Section {
                    if isChecking {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text(wantsKey ? "Saving the key…" : "Checking the code…").foregroundStyle(.secondary)
                        }
                    } else {
                        if wantsKey {
                            SecureField("API key", text: $code)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .focused($codeFocused)
                                .submitLabel(.go)
                                .onSubmit { Task { await sendCode() } }
                        } else {
                            TextField("Code from the page", text: $code, axis: .vertical)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .font(.footnote.monospaced())
                                .lineLimit(1...4)
                                .focused($codeFocused)
                                .submitLabel(.go)
                                .onSubmit { Task { await sendCode() } }
                        }
                        // The system paste control: no clipboard permission prompt.
                        PasteButton(payloadType: String.self) { strings in
                            Task { @MainActor in code = strings.first ?? "" }
                        }
                        .buttonBorderShape(.capsule)
                        .labelStyle(.titleAndIcon)
                    }
                } header: {
                    GroupHeader(wantsKey ? "2. Paste the key" : "2. Paste the code")
                } footer: {
                    if login != nil, let problem {
                        Text(problem).foregroundStyle(.red)
                    } else if wantsKey {
                        Text("\(model.hostName) hands the key to \(target.label), which keeps it as its login. It is never logged.")
                    } else {
                        Text("\(model.hostName) hands the code to \(target.label) and does not keep it.")
                    }
                }
                .disabled(login == nil)
            }
        }
    }

    /// Ask the host for a sign-in page (a new one after a failure).
    private func start() async {
        guard !starting else { return }
        starting = true
        defer { starting = false }
        let before = login?.loginId
        login = nil
        do {
            let l = try await model.startAgentLogin(target)
            login = l
            problem = nil
            // A new page has a new code; the one typed is for the old page.
            if l.loginId != before { code = "" }
        } catch {
            problem = userMessage(for: error)
        }
    }

    private func sendCode() async {
        guard let l = login, !cleanCode.isEmpty, !isChecking else { return }
        guard cleanCode.utf8.count <= RPC.maxLoginCode, !cleanCode.contains(where: \.isWhitespace) else {
            problem = wantsKey ? "That is not an API key. Copy the whole key from the dashboard." : "That is not a sign-in code. Copy the whole code from the page."
            return
        }
        codeFocused = false
        sending = true
        defer { sending = false }
        problem = nil
        do {
            let now = try await model.sendAgentLoginCode(l.loginId, code: cleanCode)
            // The end of it may already have arrived as `agent.login_changed`.
            if !AgentLoginStateName.isFinished(state) { login = now }
        } catch {
            // The host may have stopped waiting while this app was in the
            // background (the sign-in ended or timed out): get the page
            // again, which is a new one if the old is gone.
            let why = userMessage(for: error)
            await start()
            if login != nil {
                problem = login?.loginId == l.loginId ? why : (wantsKey ? "That sign-in ran out. Paste the key again." : "That sign-in ran out. Open the page again for a new code.")
            }
        }
    }

    /// News of our sign-in from the host. A failed one is over: the next try
    /// needs a new page, so the form goes back to its first step.
    private func apply(_ news: AgentLoginModel?) {
        guard let news, news.loginId == login?.loginId else { return }
        switch news.state {
        case AgentLoginStateName.failed:
            login = nil
            code = ""
            problem = news.message ?? "The sign-in failed."
        case AgentLoginStateName.cancelled:
            // Cancelled from another device.
            login = nil
            problem = "The sign-in was cancelled."
        default:
            login = news
        }
    }
}
