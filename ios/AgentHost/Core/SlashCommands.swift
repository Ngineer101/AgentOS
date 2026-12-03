import Foundation

/// A slash command the message box offers: `/review`, and what it does.
struct SlashItem: Identifiable, Hashable {
    /// With its slash: `/project:release`.
    var command: String
    var what: String

    var id: String { command }
}

/// The commands offered as you type "/" (the desktop's
/// `model::slash_suggestions`, with the same rules: change both together).
enum SlashCommands {
    /// The app's own `/btw`, then the agent's commands (its skills among
    /// them), narrowed by what is typed. Names that begin with it come
    /// first, then those with a part that does (`/rel` finds
    /// `/project:release`), then the rest that hold it. None unless the
    /// text is a slash and a word still being typed.
    static func suggestions(text: String, sideQuestions: Bool, commands: [SessionCommand]) -> [SlashItem] {
        guard text.hasPrefix("/"), !text.contains(where: \.isWhitespace) else { return [] }
        let typed = text.dropFirst().lowercased()
        func rank(_ name: String) -> Int? {
            if typed.isEmpty { return 0 }
            let name = name.lowercased()
            if name.hasPrefix(typed) { return 0 }
            let parts = name.split(whereSeparator: { $0 == ":" || $0 == "-" || $0 == "_" || $0 == "." })
            if parts.contains(where: { $0.hasPrefix(typed) }) { return 1 }
            return name.contains(typed) ? 2 : nil
        }
        var ranked: [(rank: Int, item: SlashItem)] = []
        if sideQuestions, let r = rank("btw") {
            ranked.append((r, SlashItem(command: "/btw", what: "Ask a side question without interrupting")))
        }
        for c in commands {
            // The app's own /btw is the one that answers.
            if sideQuestions && c.name == "btw" { continue }
            if let r = rank(c.name) {
                ranked.append((r, SlashItem(command: "/" + c.name, what: c.description ?? "")))
            }
        }
        // Each rank in the order the agent gave.
        return (0...2).flatMap { r in ranked.filter { $0.rank == r }.map(\.item) }
    }

    /// The command the text starts with, as written (`/review` in
    /// "/review the last commit"), when it is one of the session's.
    static func leading(text: String, sideQuestions: Bool, commands: [SessionCommand]) -> String? {
        guard text.hasPrefix("/") else { return nil }
        let word = String(text.prefix { !$0.isWhitespace })
        let name = String(word.dropFirst())
        if sideQuestions && name.lowercased() == "btw" { return word }
        return commands.contains { $0.name == name } ? word : nil
    }
}
