import XCTest
@testable import ShiibarCcCore

/// The list rows and the conversation pane's match row while a search is
/// active (DESIGN.md §4.6 "search scope", "hit navigation").
final class SearchRowsAndMatchRowTests: XCTestCase {
    // MARK: - Row highlights

    func testEveryOccurrenceOfEveryTermIsHighlighted() {
        XCTAssertEqual(SearchHighlights.spans(in: "rust and Rust in sqlite", terms: ["rust", "sql"]),
                       [0..<4, 9..<13, 17..<20])
    }

    func testHighlightsIgnoreCaseLikeThePane() {
        XCTAssertEqual(SearchHighlights.spans(in: "NEEDLE needle", terms: ["Needle"]), [0..<6, 7..<13])
    }

    func testOverlappingAndTouchingOccurrencesMergeIntoOneSpan() {
        XCTAssertEqual(SearchHighlights.spans(in: "abcdef", terms: ["abc", "bcd"]), [0..<4])
        XCTAssertEqual(SearchHighlights.spans(in: "abcdef", terms: ["abc", "def"]), [0..<6])
    }

    func testNoTermsNoHighlights() {
        XCTAssertEqual(SearchHighlights.spans(in: "anything", terms: []), [])
        XCTAssertEqual(SearchHighlights.spans(in: "", terms: ["a"]), [])
    }

    func testCanonicallyEquivalentTextIsHighlighted() {
        // bi composed (U+30D3) in the text, hi + combining dakuten in the
        // term (written as escapes to keep the source ASCII).
        XCTAssertEqual(SearchHighlights.spans(in: "x\u{30D3}y", terms: ["\u{30D2}\u{3099}"]), [1..<2])
    }

    func testMultibyteSpansCountCharacters() {
        // U+4F1A U+8A71 U+3092 U+691C U+7D22: the term is the last two.
        XCTAssertEqual(SearchHighlights.spans(in: "\u{4f1a}\u{8a71}\u{3092}\u{691c}\u{7d22}",
                                              terms: ["\u{691c}\u{7d22}"]), [3..<5])
    }

    /// The three lines a row highlights: the label (line 1), the title
    /// (line 2) and the bottom line (line 3).
    func testRowLinesCarryTheTermsTheViewHighlights() {
        let row = UnifiedListBuilder.historyRow(
            summary: UL.summary("s", cwd: "/Users/example/demo/web", title: "Web refactor",
                                lastPrompt: "fix the web view", excerpt: "\u{2026}the web excerpt"),
            isStarred: false, now: UL.now, home: UL.home)
        XCTAssertEqual(SearchHighlights.spans(in: row.label, terms: ["web"]), [5..<8])
        XCTAssertEqual(SearchHighlights.spans(in: row.title, terms: ["web"]), [0..<3])
        XCTAssertEqual(row.bottomLine, "\u{2026}the web excerpt")
        XCTAssertEqual(SearchHighlights.spans(in: row.bottomLine ?? "", terms: ["web"]), [5..<8])
    }

    // MARK: - Excerpt in place of the last prompt

    func testTheExcerptTakesTheBottomLineWhenTheResultHasOne() {
        let row = UnifiedListBuilder.historyRow(
            summary: UL.summary("s", lastPrompt: "last thing I said", excerpt: "the match\nacross lines"),
            isStarred: false, now: UL.now, home: UL.home)
        XCTAssertEqual(row.lastPrompt, "last thing I said")
        XCTAssertEqual(row.excerpt, "the match across lines", "one line")
        XCTAssertEqual(row.bottomLine, "the match across lines")
    }

    func testWithoutAnExcerptTheBottomLineIsTheLastPrompt() {
        let row = UnifiedListBuilder.historyRow(
            summary: UL.summary("s", lastPrompt: "last thing I said"),
            isStarred: false, now: UL.now, home: UL.home)
        XCTAssertNil(row.excerpt)
        XCTAssertEqual(row.bottomLine, "last thing I said")
        let empty = UnifiedListBuilder.historyRow(
            summary: UL.summary("s", lastPrompt: "said", excerpt: ""), isStarred: false, now: UL.now, home: UL.home)
        XCTAssertEqual(empty.bottomLine, "said", "an empty excerpt is none")
    }

    func testTheArchiveViewRowShowsTheExcerptToo() {
        let rows = UnifiedListBuilder.archivedRows(
            results: [UL.summary("s", lastPrompt: "said", excerpt: "matched")], agents: [],
            archived: ArchivedList(["s"]), now: UL.now, home: UL.home)
        XCTAssertEqual(rows.first?.bottomLine, "matched")
    }

    func testARunningRowShowsItsResultsExcerptOnlyWhileFiltered() {
        let agent = UL.agent("iterm2:A", session: "s", task: "the task")
        let results = [UL.summary("s", excerpt: "the excerpt")]
        let filtered = UnifiedListBuilder.runningRows(
            agents: [agent], results: results, isFiltered: true, now: UL.now, home: UL.home)
        XCTAssertEqual(filtered.first?.bottomLine, "the excerpt")
        XCTAssertEqual(filtered.first?.lastPrompt, "the task")
        let unfiltered = UnifiedListBuilder.runningRows(
            agents: [agent], results: results, isFiltered: false, now: UL.now, home: UL.home)
        XCTAssertEqual(unfiltered.first?.bottomLine, "the task", "not searching: unchanged")
        let noExcerpt = UnifiedListBuilder.runningRows(
            agents: [agent], results: [UL.summary("s")], isFiltered: true, now: UL.now, home: UL.home)
        XCTAssertEqual(noExcerpt.first?.bottomLine, "the task")
    }

    func testTheSearchResultDecodesTheExcerpt() throws {
        let present = try XCTUnwrap(ConversationSearchResult.decode(
            #"{"conversations":[{"session_id":"s","cwd":null,"title":null,"updated_at":5,"live":false,"last_prompt":"p","excerpt":"e"}]}"#))
        XCTAssertEqual(present.conversations.first?.excerpt, "e")
        let missing = try XCTUnwrap(ConversationSearchResult.decode(
            #"{"conversations":[{"session_id":"s","cwd":null,"title":null,"updated_at":5,"live":false,"last_prompt":"p"}]}"#))
        XCTAssertNil(missing.conversations.first?.excerpt)
    }

    // MARK: - Match row

    func testNotSearchingHasNoMatchRow() {
        for pane in [ConversationMatchRow.Pane.noSelection, .noConversationToShow, .loading, .loadError, .messages] {
            XCTAssertNil(ConversationMatchRow.state(isSearching: false, pane: pane, hitCount: 3, currentHitIndex: 2),
                         "\(pane)")
        }
    }

    func testMatchesShowTheCounter() {
        let row = ConversationMatchRow.state(isSearching: true, pane: .messages, hitCount: 3, currentHitIndex: 0)
        XCTAssertEqual(row, .matches(current: 1, total: 3))
        XCTAssertEqual(row?.text, "Match 1 of 3")
        XCTAssertEqual(row?.showsNavigation, true)
        XCTAssertEqual(ConversationMatchRow.state(isSearching: true, pane: .messages, hitCount: 3, currentHitIndex: nil),
                       .matches(current: 3, total: 3), "no position yet: the latest")
    }

    func testNoMatchesInTheShownMessages() {
        let row = ConversationMatchRow.state(isSearching: true, pane: .messages, hitCount: 0, currentHitIndex: nil)
        XCTAssertEqual(row, .noMatches)
        XCTAssertEqual(row?.text, "No matches in the messages")
        XCTAssertEqual(row?.showsNavigation, false)
    }

    func testTheRowIsEmptyWithoutMessagesToCountIn() {
        for pane in [ConversationMatchRow.Pane.noSelection, .noConversationToShow, .loading, .loadError] {
            let row = ConversationMatchRow.state(isSearching: true, pane: pane, hitCount: 0, currentHitIndex: nil)
            XCTAssertEqual(row, .empty, "\(pane)")
            XCTAssertNil(row?.text, "\(pane)")
            XCTAssertEqual(row?.showsNavigation, false, "\(pane)")
        }
    }

    // MARK: - Bottom pane room for the match row (§4.5 "bottom pane")

    func testTheBottomPaneShowsTheMatchRowOnlyWhenBothRowsFit() {
        XCTAssertTrue(ConversationMatchRow.fitsBottomPane(paneHeight: 77, titleRowHeight: 48, matchRowHeight: 29),
                      "exactly the two rows")
        XCTAssertTrue(ConversationMatchRow.fitsBottomPane(paneHeight: 300, titleRowHeight: 48, matchRowHeight: 29))
        XCTAssertFalse(ConversationMatchRow.fitsBottomPane(paneHeight: 76.5, titleRowHeight: 48, matchRowHeight: 29),
                       "short of the two rows: no row at all")
        XCTAssertFalse(ConversationMatchRow.fitsBottomPane(paneHeight: 48, titleRowHeight: 48, matchRowHeight: 29),
                       "the title row alone (the lowest normal step)")
    }
}
