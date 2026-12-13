// The search field's input rules (DESIGN.md §4.6 "search field"): typing
// edits the text only; Enter runs the search (or ends it when the text is
// empty); ↑ / ↓ browse the queries searched before. The searched query —
// not the field's text — decides the list, the "Results for" line and the
// in-conversation hits. The daemon request and the views live in
// ShiibarCcApp; the decisions live here so they can be unit-tested.

import Foundation

/// What Enter in the search field does, and when the field shows that its
/// text has not been searched yet.
public enum SearchSubmission {
    public enum Action: Equatable, Sendable {
        /// Search with this query (trimmed, NFC).
        case search(String)
        /// The text is empty: end the search and show the browse list.
        case endSearch
    }

    /// The text as it is searched and compared: surrounding whitespace
    /// (full-width included) trimmed, NFC (§4.6 / §8.38(12)).
    public static func normalized(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines).precomposedStringWithCanonicalMapping
    }

    /// Enter in the search field (never during an IME composition: the key
    /// goes to the input method then).
    public static func decide(fieldText: String) -> Action {
        let query = normalized(fieldText)
        return ConversationsQuery.shouldIssueSearch(query) ? .search(query) : .endSearch
    }

    /// The field shows the "not yet searched" mark (↩) while its text could
    /// be searched (any non-blank text) and differs from the searched query
    /// (`searchedQuery`: nil while no search is active).
    public static func showsUnsearchedMark(fieldText: String, searchedQuery: String?) -> Bool {
        let query = normalized(fieldText)
        guard ConversationsQuery.shouldIssueSearch(query) else { return false }
        return query != searchedQuery
    }

    /// The mark's tooltip and accessibility label.
    public static let unsearchedMarkHelp = "Press Return to search"
}

/// The line above the list while a search is active:
/// `Results for “<query>” · <N>`, N = the result rows shown.
public struct SearchResultsLine: Equatable, Sendable {
    public let query: String
    public let count: Int

    /// nil while no search is active (the line is hidden).
    public init?(searchedQuery: String?, count: Int) {
        guard let searchedQuery else { return nil }
        self.query = searchedQuery
        self.count = count
    }

    /// The text before the query.
    public var prefix: String { "Results for \u{201C}" }
    /// The text after the query.
    public var suffix: String { "\u{201D} \u{00B7} \(count)" }
    /// The whole line.
    public var text: String { prefix + query + suffix }
}

/// The queries searched with Enter, newest first: de-duplicated (searching
/// an entry again moves it to the top), at most `limit` entries. Shared by
/// the popover and the window, persisted in UserDefaults.
public struct SearchHistory: Equatable, Sendable {
    public static let limit = 20

    public private(set) var entries: [String]

    public init(entries: [String] = []) {
        self.entries = []
        for entry in entries.reversed() {
            push(entry)
        }
    }

    /// Records a searched query at the top. Empty text is not recorded.
    public mutating func push(_ query: String) {
        let normalized = SearchSubmission.normalized(query)
        guard !normalized.isEmpty else { return }
        entries.removeAll { $0 == normalized }
        entries.insert(normalized, at: 0)
        if entries.count > Self.limit {
            entries.removeLast(entries.count - Self.limit)
        }
    }

    /// The stored entries (`MainSurfaceDefaultsKeys.searchHistory`). A
    /// value that is not an array of strings reads as no history; the rules
    /// of `push` apply to what is read.
    public static func decode(_ stored: Any?) -> SearchHistory {
        guard let entries = stored as? [String] else { return SearchHistory() }
        return SearchHistory(entries: entries)
    }

    public static func load(from defaults: UserDefaults) -> SearchHistory {
        decode(defaults.object(forKey: MainSurfaceDefaultsKeys.searchHistory))
    }

    public func save(to defaults: UserDefaults) {
        defaults.set(entries, forKey: MainSurfaceDefaultsKeys.searchHistory)
    }
}

/// ↑ / ↓ in the search field, like a shell's history: ↑ shows the previous
/// (older) entry, ↓ the next (newer) one; going below the newest entry
/// brings back the text typed before the browsing started. Showing an entry
/// does not search. Any other edit of the text ends the browsing (`reset`).
public struct SearchHistoryBrowser: Equatable, Sendable {
    /// The index of the entry shown; nil while not browsing.
    public private(set) var cursor: Int?
    /// The field's text when the browsing started.
    public private(set) var draft: String = ""

    public init() {}

    /// ↑: the text to show, or nil when nothing changes (no history, or
    /// the oldest entry is already shown).
    public mutating func older(entries: [String], currentText: String) -> String? {
        guard !entries.isEmpty else { return nil }
        guard let cursor else {
            draft = currentText
            self.cursor = 0
            return entries[0]
        }
        let next = min(cursor + 1, entries.count - 1)
        guard next != cursor else { return nil }
        self.cursor = next
        return entries[next]
    }

    /// ↓: the text to show, or nil when nothing changes (not browsing).
    public mutating func newer(entries: [String]) -> String? {
        guard let cursor else { return nil }
        if cursor == 0 || entries.isEmpty {
            self.cursor = nil
            return draft
        }
        let next = min(cursor - 1, entries.count - 1)
        self.cursor = next
        return entries[next]
    }

    /// The text was edited, searched or cleared: browsing ends.
    public mutating func reset() {
        cursor = nil
        draft = ""
    }
}
