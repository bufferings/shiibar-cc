import XCTest

@testable import ShiibarCcCore

/// The search field's input rules (DESIGN.md §4.6 "search field"): what
/// Enter does, the "not yet searched" mark, the "Results for" line, and the
/// search history with its ↑ / ↓ browsing. CJK fixture text is written as
/// unicode escapes (repo language rule).
final class SearchInputTests: XCTestCase {
    // "left-navi" in katakana; NFD writes hi (U+30D2) + combining dakuten.
    private let navNFD = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D2}\u{3099}"
    private let navNFC = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D3}"

    // MARK: - Enter

    func testEnterDecision() {
        let cases: [(String, String, SearchSubmission.Action)] = [
            ("empty", "", .endSearch),
            ("whitespace only", "  \u{3000} ", .endSearch),
            ("one character", "a", .search("a")),
            ("one character with spaces", "  a ", .search("a")),
            ("one multi-byte character", "\u{3000}\u{691C}\u{3000}", .search("\u{691C}")),
            ("two characters", "ab", .search("ab")),
            ("trimmed", "  needle  ", .search("needle")),
            ("full-width space trimmed", "\u{3000}needle\u{3000}", .search("needle")),
            ("NFC", navNFD, .search(navNFC)),
            ("1-character terms", "a b", .search("a b")),
            ("terms of mixed lengths", "a bc", .search("a bc")),
        ]
        for (name, text, expected) in cases {
            XCTAssertEqual(SearchSubmission.decide(fieldText: text), expected, name)
        }
    }

    // MARK: - The "not yet searched" mark

    func testUnsearchedMarkVisibility() {
        let cases: [(String, String, String?, Bool)] = [
            ("empty, no search", "", nil, false),
            ("whitespace only, no search", "  \u{3000} ", nil, false),
            ("one character, no search", "a", nil, true),
            ("two characters, no search", "ab", nil, true),
            ("the searched query", "ab", "ab", false),
            ("the searched query with spaces", "  ab ", "ab", false),
            ("the searched query in NFD", navNFD, navNFC, false),
            ("edited after the search", "abc", "ab", true),
            ("emptied after the search", "", "ab", false),
            ("one character after the search", "a", "ab", true),
            ("the searched 1-character query", " a ", "a", false),
        ]
        for (name, text, searched, expected) in cases {
            XCTAssertEqual(
                SearchSubmission.showsUnsearchedMark(fieldText: text, searchedQuery: searched), expected, name)
        }
        XCTAssertEqual(SearchSubmission.unsearchedMarkHelp, "Press Return to search")
    }

    // MARK: - "Results for"

    func testResultsLine() {
        XCTAssertNil(SearchResultsLine(searchedQuery: nil, count: 3), "hidden while no search is active")
        let line = SearchResultsLine(searchedQuery: "needle", count: 7)
        XCTAssertEqual(line?.text, "Results for \u{201C}needle\u{201D} \u{00B7} 7")
        XCTAssertEqual(line?.query, "needle")
        XCTAssertEqual(line?.prefix, "Results for \u{201C}")
        XCTAssertEqual(line?.suffix, "\u{201D} \u{00B7} 7")
        XCTAssertEqual(SearchResultsLine(searchedQuery: "ab", count: 0)?.text,
                       "Results for \u{201C}ab\u{201D} \u{00B7} 0")
    }

    // MARK: - History

    func testHistoryPushDedupeAndOrder() {
        var history = SearchHistory()
        history.push("alpha")
        history.push("beta")
        history.push("gamma")
        XCTAssertEqual(history.entries, ["gamma", "beta", "alpha"], "newest first")
        history.push("alpha")
        XCTAssertEqual(history.entries, ["alpha", "gamma", "beta"], "a repeated query moves to the top")
        history.push("  beta ")
        XCTAssertEqual(history.entries, ["beta", "alpha", "gamma"], "compared after the trim")
        history.push(navNFD)
        history.push(navNFC)
        XCTAssertEqual(history.entries, [navNFC, "beta", "alpha", "gamma"], "compared after NFC")
        history.push("   ")
        XCTAssertEqual(history.entries.count, 4, "empty text is not recorded")
    }

    func testHistoryKeepsTheNewestTwenty() {
        XCTAssertEqual(SearchHistory.limit, 20)
        var history = SearchHistory()
        for index in 1...25 {
            history.push("query \(index)")
        }
        XCTAssertEqual(history.entries.count, 20)
        XCTAssertEqual(history.entries.first, "query 25")
        XCTAssertEqual(history.entries.last, "query 6")
    }

    func testHistoryPersistsInTheInjectedDefaults() {
        let defaults = InMemoryDefaults()
        XCTAssertEqual(SearchHistory.load(from: defaults).entries, [], "nothing stored: no history")
        var history = SearchHistory()
        history.push("alpha")
        history.push("beta")
        history.save(to: defaults)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.searchHistory) as? [String], ["beta", "alpha"])
        XCTAssertEqual(SearchHistory.load(from: defaults), history)
        XCTAssertEqual(MainSurfaceDefaultsKeys.searchHistory, "cc.shiibar.searchHistory")
    }

    func testHistoryDecodingAppliesThePushRules() {
        XCTAssertEqual(SearchHistory.decode(nil).entries, [])
        XCTAssertEqual(SearchHistory.decode("alpha").entries, [], "not an array of strings")
        XCTAssertEqual(SearchHistory.decode([1, 2]).entries, [])
        XCTAssertEqual(SearchHistory.decode(["beta", " alpha ", "beta", ""]).entries, ["beta", "alpha"])
        let many = (1...30).map { "query \($0)" }
        let decoded = SearchHistory.decode(many).entries
        XCTAssertEqual(decoded.count, 20)
        XCTAssertEqual(decoded.first, "query 1", "the stored order stays: newest first")
    }

    // MARK: - ↑ / ↓ browsing

    func testBrowsingOlderAndNewerRestoresTheDraft() {
        let entries = ["gamma", "beta", "alpha"]
        var browser = SearchHistoryBrowser()
        XCTAssertNil(browser.newer(entries: entries), "↓ before browsing: nothing")
        XCTAssertEqual(browser.older(entries: entries, currentText: "draft"), "gamma")
        XCTAssertEqual(browser.older(entries: entries, currentText: "gamma"), "beta")
        XCTAssertEqual(browser.older(entries: entries, currentText: "beta"), "alpha")
        XCTAssertNil(browser.older(entries: entries, currentText: "alpha"), "the oldest: nothing")
        XCTAssertEqual(browser.newer(entries: entries), "beta")
        XCTAssertEqual(browser.newer(entries: entries), "gamma")
        XCTAssertEqual(browser.newer(entries: entries), "draft", "below the newest: the typed text")
        XCTAssertNil(browser.cursor)
        XCTAssertNil(browser.newer(entries: entries), "no longer browsing")
    }

    func testBrowsingWithEmptyHistoryDoesNothing() {
        var browser = SearchHistoryBrowser()
        XCTAssertNil(browser.older(entries: [], currentText: "draft"))
        XCTAssertNil(browser.newer(entries: []))
        XCTAssertNil(browser.cursor)
    }

    func testResetStartsTheBrowsingOver() {
        let entries = ["gamma", "beta"]
        var browser = SearchHistoryBrowser()
        _ = browser.older(entries: entries, currentText: "first")
        _ = browser.older(entries: entries, currentText: "gamma")
        browser.reset()
        XCTAssertEqual(browser.older(entries: entries, currentText: "edited"), "gamma", "from the newest again")
        XCTAssertEqual(browser.newer(entries: entries), "edited", "the new draft")
    }
}
