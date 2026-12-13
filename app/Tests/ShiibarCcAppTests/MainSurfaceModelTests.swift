import AppKit
import ShiibarCcCore
import Combine
import XCTest
@testable import ShiibarCcApp

/// The shared model of the popover and the window (M44; DESIGN.md §4.5 /
/// §4.6): the search pipeline (Enter, NFC, stale results, history, Refresh), index on
/// open, the row verbs and their outcomes, keys, stars, the pin, and the
/// message line. Every outward action is a spy — no real daemon,
/// pasteboard, browser, state dir, or `UserDefaults.standard`. CJK fixture
/// text is written as unicode escapes (repo language rule).
@MainActor
final class MainSurfaceModelTests: XCTestCase {
    @MainActor
    private final class Spy {
        let requester = StubDaemonRequester()
        var searches: [StubDaemonRequester.Sent] = []
        var shows: [StubDaemonRequester.Sent] = []
        /// The index on open.
        var indexes: [StubDaemonRequester.Stream] = []
        /// The conversation pane's own index runs.
        var paneIndexes: [StubDaemonRequester.Stream] = []
        /// The row verbs and `seen`.
        var commands: [StubDaemonRequester.Sent] = []
        /// `marks` and the mark changes.
        var marks: [StubDaemonRequester.Sent] = []

        /// Sort every request the model makes into the lists above.
        func attach() {
            requester.onSend = { [unowned self] sent in
                switch sent.request {
                case .conversationsSearch: self.searches.append(sent)
                case .conversationsShow: self.shows.append(sent)
                case .focus, .openResumeWindow, .seen: self.commands.append(sent)
                case .marks, .mark: self.marks.append(sent)
                default: break
                }
            }
            requester.onStream = { [unowned self] stream in
                if stream.label == MainSurfaceModel.paneIndexLabel {
                    self.paneIndexes.append(stream)
                } else {
                    self.indexes.append(stream)
                }
            }
        }
        /// Refresh's `reconcile` requests to the daemon.
        var reconciles: [@MainActor (ReconcileRequestOutcome) -> Void] = []
        /// Reconcile statuses handed to `onReconcileStatus`.
        var reconcileStatuses: [ReconcileStatus] = []
        var closePopoverCount = 0
        var permissionDeniedCount = 0
        var keepOnTopChanges: [Bool] = []
        var surfaceShownCount = 0
        /// `onFocusList` calls (the AppKit layer resigns the search field).
        var focusListSurfaces: [MainSurface] = []
        /// Delayed actions handed to the injected scheduler (never run by
        /// the clock — a test fires them explicitly).
        var scheduled: [(seconds: Double, action: @MainActor () -> Void)] = []
    }

    private var spy = Spy()
    private var defaults = InMemoryDefaults()

    override func setUp() {
        super.setUp()
        defaults = InMemoryDefaults()
        defaults.startWithTheListOnly()
    }

    private func makeModel() -> MainSurfaceModel {
        spy = Spy()
        let spy = self.spy
        spy.attach()
        let model = MainSurfaceModel(
            home: "/Users/example",
            defaults: defaults,
            textSize: TextSizeStore(defaults: defaults),
            requester: spy.requester,
            resumeTerminal: { "apple-terminal" },
            schedule: { seconds, action in spy.scheduled.append((seconds: seconds, action: action)) },
            markReadSchedule: { _, _ in }
        )
        model.onClosePopover = { spy.closePopoverCount += 1 }
        model.onPermissionDenied = { spy.permissionDeniedCount += 1 }
        model.requestReconcile = { completion in spy.reconciles.append(completion) }
        model.onReconcileStatus = { spy.reconcileStatuses.append($0) }
        model.onKeepOnTopChanged = { spy.keepOnTopChanges.append($0) }
        model.onSurfaceShown = { spy.surfaceShownCount += 1 }
        model.onFocusList = { spy.focusListSurfaces.append($0) }
        return model
    }

    private func summaryJSON(_ id: String, live: Bool = false, cwd: String? = "/Users/example/demo") -> String {
        let cwdValue = cwd.map { "\"\($0)\"" } ?? "null"
        return #"{"session_id":"\#(id)","cwd":\#(cwdValue),"title":"title \#(id)","updated_at":1,"live":\#(live),"last_prompt":null}"#
    }

    private func resultJSON(_ ids: [String]) -> String {
        #"{"conversations":[\#(ids.map { summaryJSON($0) }.joined(separator: ","))]}"#
    }

    private func ok(_ line: String) -> DaemonReply { .reply(line) }
    /// A `conversations_show` answer holding the conversation.
    private func showOK(_ detailJSON: String) -> DaemonReply { .reply(StubReply.show(detailJSON)) }
    /// No answer (no daemon).
    private let failed = DaemonReply.failure(.connect("no daemon"))

    private func pump(until condition: () -> Bool, timeout: TimeInterval = 3) {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline, !condition() {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
    }

    private func waitForSearches(_ count: Int) {
        pump(until: { spy.searches.count >= count })
    }

    /// Show the popover with a warm index and deliver `ids` as History.
    private func openPopover(_ model: MainSurfaceModel, delivering ids: [String]) {
        model.surfaceDidShow(.popover)
        XCTAssertEqual(spy.indexes.count, 1, "showing runs the index once")
        spy.indexes.last?.finish(succeeded: true)
        XCTAssertEqual(spy.searches.count, 1, "the index is followed by a search")
        spy.searches[0].completion(ok(resultJSON(ids)))
    }

    private func agent(_ target: String, session: String) -> Agent {
        Agent(target: target, status: .idle, unreviewed: false, sessionId: session,
              cwd: "/Users/example/demo", task: nil, message: nil, createdAt: 1, since: 0, lastSeen: 0)
    }

    // "left-navi" in katakana; NFD writes hi (U+30D2) + combining dakuten.
    private let navNFD = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D2}\u{3099}"
    private let navNFC = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D3}"

    // MARK: - Search pipeline (§4.6)

    /// §4.6 "search field": typing never searches; the list, the searched
    /// query and "searching" stay as they were.
    func testTypingDoesNotSearch() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        for step in ["n", "ne", "nee", "needle"] {
            model.query = step
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        XCTAssertEqual(spy.searches.count, 1, "typing issues no search")
        XCTAssertNil(model.searchedQuery)
        XCTAssertFalse(model.list.isSearching)
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"], "the list stays")
    }

    /// Enter in the search field searches at once with the trimmed text,
    /// records it in the history, and leaves the focus and the selection
    /// alone.
    func testEnterSearchesAtOnceAndRecordsTheHistory() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.query = "  needle "
        XCTAssertEqual(key(model, .returnKey, searchFieldFocused: true), .consumed)
        XCTAssertEqual(spy.searches.count, 2, "at once, without a delay")
        XCTAssertEqual(spy.searches[1].request, .conversationsSearch(query: "needle"))
        XCTAssertEqual(model.searchedQuery, "needle")
        XCTAssertEqual(model.query, "  needle ", "the field keeps its text")
        XCTAssertTrue(model.list.isSearching, "searching before any result")
        XCTAssertTrue(spy.focusListSurfaces.isEmpty, "focus stays in the search field")
        XCTAssertTrue(model.list.isSearchFieldFocused)
        XCTAssertEqual(model.searchHistory.entries, ["needle"])
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.searchHistory) as? [String], ["needle"])
        spy.searches[1].completion(ok(resultJSON(["b"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["b"])
        XCTAssertNil(model.list.selection, "Enter selects no row")
    }

    func testDecomposedQueryDispatchesComposed() {
        let model = makeModel()
        model.searchFor(navNFD)
        XCTAssertEqual(spy.searches.first?.request, .conversationsSearch(query: navNFC))
        XCTAssertEqual(model.searchedQuery, navNFC)
    }

    /// Enter with a 1-character text searches like any other non-blank
    /// text: the search runs and the query is recorded.
    func testEnterWithOneCharacterSearches() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.query = " a "
        XCTAssertEqual(key(model, .returnKey, searchFieldFocused: true), .consumed)
        XCTAssertEqual(spy.searches.count, 2)
        XCTAssertEqual(spy.searches[1].request, .conversationsSearch(query: "a"))
        XCTAssertEqual(model.searchedQuery, "a")
        XCTAssertEqual(model.searchHistory.entries, ["a"])
        spy.searches[1].completion(ok(resultJSON(["b"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["b"])
        model.query = "n"
        model.submitSearch()
        XCTAssertEqual(spy.searches.count, 3)
        XCTAssertEqual(spy.searches[2].request, .conversationsSearch(query: "n"))
        XCTAssertEqual(model.searchedQuery, "n")
        XCTAssertEqual(model.searchHistory.entries, ["n", "a"])
    }

    /// Deleting the whole text keeps the results until Enter; Enter on the
    /// empty field ends the search and shows the browse list.
    func testEmptyingTheTextKeepsTheResultsUntilEnter() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.searchFor("needle")
        spy.searches[1].completion(ok(resultJSON(["b"])))
        model.query = "needl"
        model.query = ""
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        XCTAssertEqual(spy.searches.count, 2, "deleting the text searches nothing")
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["b"], "the results stay")
        XCTAssertTrue(model.list.isSearching)
        XCTAssertEqual(model.searchedQuery, "needle")
        XCTAssertEqual(key(model, .returnKey, searchFieldFocused: true), .consumed)
        XCTAssertEqual(spy.searches.count, 3)
        XCTAssertEqual(spy.searches[2].request, .conversationsSearch(query: ""))
        XCTAssertNil(model.searchedQuery)
        XCTAssertFalse(model.list.isSearching, "the search ends before the browse result")
        spy.searches[2].completion(ok(resultJSON(["a", "b"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"])
        XCTAssertEqual(model.searchHistory.entries, ["needle"], "ending a search records nothing")
        // Enter on an empty field with no search runs nothing.
        model.query = "   "
        model.submitSearch()
        XCTAssertEqual(spy.searches.count, 3)
        XCTAssertEqual(model.query, "")
    }

    /// Esc in the search field with text and the clear button empty the
    /// field and return to the browse list at once.
    func testEscapeAndTheClearButtonEndTheSearch() {
        for useEscape in [true, false] {
            let name = useEscape ? "Esc" : "clear button"
            let model = makeModel()
            openPopover(model, delivering: ["a", "b"])
            model.searchFor("needle")
            spy.searches[1].completion(ok(resultJSON(["b"])))
            model.query = "needle more"
            if useEscape {
                XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed, name)
            } else {
                model.clearSearch()
            }
            XCTAssertEqual(model.query, "", name)
            XCTAssertNil(model.searchedQuery, name)
            XCTAssertFalse(model.list.isSearching, name)
            XCTAssertEqual(spy.searches.count, 3, name)
            XCTAssertEqual(spy.searches[2].request, .conversationsSearch(query: ""), name)
            spy.searches[2].completion(ok(resultJSON(["a", "b"])))
            XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"], name)
            XCTAssertEqual(spy.closePopoverCount, 0, name)
        }
    }

    /// §4.5 "key operations": with the text deleted (Delete) during a
    /// search, Esc in the search field still ends the search and shows the
    /// browse list; the next Esc deselects, and the one after closes the
    /// popover.
    func testEscapeAfterDeletingTheTextEndsTheSearchThenDeselectsThenCloses() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.searchFor("needle")
        spy.searches[1].completion(ok(resultJSON(["b"])))
        model.rowClicked(.conversation(sessionID: "b"))
        model.query = ""
        XCTAssertTrue(model.list.isSearching, "deleting the text keeps the search")
        XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed)
        XCTAssertNil(model.searchedQuery, "Esc ends the search")
        XCTAssertFalse(model.list.isSearching)
        XCTAssertEqual(spy.searches.count, 3)
        XCTAssertEqual(spy.searches[2].request, .conversationsSearch(query: ""))
        XCTAssertNotNil(model.list.selection, "the search goes first")
        spy.searches[2].completion(ok(resultJSON(["a", "b"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"])
        XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed)
        XCTAssertNil(model.list.selection, "then Esc deselects")
        XCTAssertEqual(spy.closePopoverCount, 0)
        XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed)
        XCTAssertEqual(spy.closePopoverCount, 1, "then Esc closes the popover")
        XCTAssertEqual(spy.searches.count, 3, "no further search")
    }

    /// With list focus, Esc leaves an active search alone (the same focus
    /// rule as clearing the text): it deselects first.
    func testEscapeWithListFocusKeepsTheSearch() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.searchFor("needle")
        spy.searches[1].completion(ok(resultJSON(["b"])))
        model.rowClicked(.conversation(sessionID: "b"))
        XCTAssertEqual(key(model, .escape, searchFieldFocused: false), .consumed)
        XCTAssertNil(model.list.selection)
        XCTAssertEqual(model.searchedQuery, "needle")
        XCTAssertEqual(model.query, "needle")
        XCTAssertEqual(spy.searches.count, 2)
    }

    /// ↑ / ↓ in the search field browse the history like a shell: no
    /// search, no selection move; below the newest entry the typed text
    /// comes back; ignored while an input method composes.
    func testArrowKeysInTheSearchFieldBrowseTheHistory() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.query = "draft"
        XCTAssertEqual(key(model, .upArrow, searchFieldFocused: true), .consumed)
        XCTAssertEqual(key(model, .downArrow, searchFieldFocused: true), .consumed)
        XCTAssertEqual(model.query, "draft", "no history: nothing")
        XCTAssertNil(model.list.selection, "the arrows in the search field move no selection")
        model.searchFor("alpha")
        model.searchFor("beta")
        let searches = spy.searches.count
        model.query = "dra"

        let up = { self.key(model, .upArrow, searchFieldFocused: true) }
        let down = { self.key(model, .downArrow, searchFieldFocused: true) }
        XCTAssertEqual(up(), .consumed)
        XCTAssertEqual(model.query, "beta")
        XCTAssertEqual(up(), .consumed)
        XCTAssertEqual(model.query, "alpha")
        XCTAssertEqual(up(), .consumed)
        XCTAssertEqual(model.query, "alpha", "the oldest stays")
        XCTAssertEqual(down(), .consumed)
        XCTAssertEqual(model.query, "beta")
        XCTAssertEqual(down(), .consumed)
        XCTAssertEqual(model.query, "dra", "below the newest: the typed text")
        XCTAssertEqual(down(), .consumed)
        XCTAssertEqual(model.query, "dra")
        XCTAssertEqual(spy.searches.count, searches, "browsing does not search")
        XCTAssertEqual(model.searchedQuery, "beta")
        XCTAssertNil(model.list.selection)

        XCTAssertEqual(key(model, .upArrow, marked: true, searchFieldFocused: true), .passThrough,
                       "the input method gets ↑ while it composes")
        XCTAssertEqual(model.query, "dra")

        // An edit ends the browsing: the edited text is the new draft.
        XCTAssertEqual(up(), .consumed)
        model.query = "beta 2"
        XCTAssertEqual(down(), .consumed)
        XCTAssertEqual(model.query, "beta 2", "not browsing any more")
        XCTAssertEqual(up(), .consumed)
        XCTAssertEqual(model.query, "beta")
        XCTAssertEqual(down(), .consumed)
        XCTAssertEqual(model.query, "beta 2")

        // Enter on a recalled entry searches it and moves it to the top.
        XCTAssertEqual(up(), .consumed)
        XCTAssertEqual(up(), .consumed)
        XCTAssertEqual(model.query, "alpha")
        XCTAssertEqual(key(model, .returnKey, searchFieldFocused: true), .consumed)
        XCTAssertEqual(model.searchedQuery, "alpha")
        XCTAssertEqual(model.searchHistory.entries, ["alpha", "beta"])
    }

    /// The history is kept in the injected defaults: another model (the
    /// next launch) reads it back; 20 entries at most.
    func testSearchHistoryPersists() {
        let model = makeModel()
        for index in 1...21 {
            model.searchFor("query \(index)")
        }
        model.searchFor("query 5")
        let next = makeModel()
        XCTAssertEqual(next.searchHistory.entries.count, 20)
        XCTAssertEqual(next.searchHistory.entries.first, "query 5")
        XCTAssertEqual(next.searchHistory.entries.dropFirst().first, "query 21")
        XCTAssertFalse(next.searchHistory.entries.contains("query 1"), "the oldest went")
        next.query = ""
        XCTAssertEqual(key(next, .upArrow, searchFieldFocused: true), .consumed)
        XCTAssertEqual(next.query, "query 5")
    }

    /// The "not yet searched" mark and the "Results for" line (§4.6
    /// "search field").
    func testUnsearchedMarkAndResultsLine() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        XCTAssertFalse(model.showsUnsearchedMark)
        XCTAssertNil(model.searchResultsLine, "hidden while no search is active")
        model.query = "  "
        XCTAssertFalse(model.showsUnsearchedMark, "blank text")
        model.query = "n"
        XCTAssertTrue(model.showsUnsearchedMark, "one character")
        model.query = "needle"
        XCTAssertTrue(model.showsUnsearchedMark)
        XCTAssertNil(model.searchResultsLine)
        model.submitSearch()
        XCTAssertFalse(model.showsUnsearchedMark, "Enter searched it")
        spy.searches[1].completion(ok(resultJSON(["b"])))
        XCTAssertEqual(model.searchResultsLine?.text, "Results for \u{201C}needle\u{201D} \u{00B7} 1")
        model.query = "needle more"
        XCTAssertTrue(model.showsUnsearchedMark)
        XCTAssertEqual(model.searchResultsLine?.query, "needle", "the searched query, not the field's text")
        model.query = ""
        XCTAssertFalse(model.showsUnsearchedMark)
        XCTAssertEqual(model.searchResultsLine?.query, "needle")
        model.submitSearch()
        XCTAssertNil(model.searchResultsLine)
        spy.searches[2].completion(ok(resultJSON(["a", "b"])))
        model.searchFor("ab")
        spy.searches[3].completion(ok(resultJSON(["a", "b"])))
        XCTAssertEqual(model.searchResultsLine?.count, 2, "every result row shown")
    }

    /// Refresh runs the searched query again, not the field's text.
    func testRefreshRunsTheSearchedQuery() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.searchFor("needle")
        model.query = "other"
        model.refresh()
        XCTAssertEqual(spy.searches.last?.request, .conversationsSearch(query: "needle"))
    }

    func testStaleResultNeverOverwritesTheNewest() {
        let model = makeModel()
        model.searchFor("left")
        model.searchFor("left navi")
        XCTAssertEqual(spy.searches.count, 2)
        spy.searches[1].completion(ok(resultJSON(["new"])))
        spy.searches[0].completion(ok(resultJSON(["old-a", "old-b"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["new"])
    }

    func testCancelledSearchFailureDoesNotFlagAnError() {
        let model = makeModel()
        model.searchFor("left")
        model.searchFor("left navi")
        XCTAssertEqual(spy.searches.count, 2)
        spy.searches[1].completion(ok(resultJSON(["new"])))
        spy.searches[0].completion(failed)
        XCTAssertNil(model.messageError)
        XCTAssertNil(model.messageText)
    }

    func testSearchFailureKeepsThePreviousListAndShowsTheError() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.searchFor("zz")
        XCTAssertEqual(spy.searches.count, 2)
        spy.searches[1].completion(failed)
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"])
        XCTAssertEqual(model.messageText, "Search failed")
        // §4.6: the error clears on the next successful fetch.
        model.refresh()
        waitForSearches(3)
        spy.searches[2].completion(ok(resultJSON(["a"])))
        XCTAssertNil(model.messageError)
    }

    /// A notification click clears the search: a filtered result of a
    /// search started before the click is dropped, so the clicked row
    /// stays in Running and selected until the browse result of the search
    /// started after the click arrives.
    func testFilteredResultInFlightAtANotificationClickIsDropped() {
        let model = makeModel()
        model.agentsUpdated([agent("process:4242", session: "sp")])
        openPopover(model, delivering: ["h1"])
        let clicked = UnifiedRowKey.running(target: "process:4242")
        model.searchFor("needle")
        XCTAssertEqual(spy.searches.count, 2)
        spy.searches[1].completion(ok(resultJSON(["h1"])))
        XCTAssertFalse(model.list.runningRows.contains { $0.id == clicked }, "the filtered result hides the row")
        model.searchFor("needle more")
        XCTAssertEqual(spy.searches.count, 3)

        model.notificationClicked(target: "process:4242")
        XCTAssertEqual(model.query, "")
        XCTAssertNil(model.searchedQuery)
        XCTAssertEqual(model.list.selection?.key, clicked)
        spy.searches[2].completion(ok(resultJSON(["h1"])))
        XCTAssertEqual(model.list.selection?.key, clicked, "the result of the earlier search is dropped")
        XCTAssertTrue(model.list.runningRows.contains { $0.id == clicked })

        XCTAssertEqual(spy.searches.count, 4)
        XCTAssertEqual(spy.searches[3].request, .conversationsSearch(query: ""))
        spy.searches[3].completion(ok(resultJSON(["h1", "h2"])))
        XCTAssertEqual(model.list.selection?.key, clicked)
        XCTAssertTrue(model.list.runningRows.contains { $0.id == clicked })
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["h1", "h2"])
    }

    // MARK: - Refresh: the header row's Refresh button and ⌘R (§4.6 / §9)

    /// Refresh's `reconcile` requests, answered with a complete round or a
    /// failed gather.
    private struct ReconcileRequest {
        let complete: @MainActor (ReconcileRequestOutcome) -> Void

        @MainActor func answerCompleteRound() {
            complete(.answered(MainSurfaceModelTests.status()))
        }

        @MainActor func answerFailedGather() {
            complete(.answered(MainSurfaceModelTests.status(
                complete: false, error: "claude agents could not be run: not found")))
        }
    }

    private static func status(complete: Bool = true, permissionDenied: [String] = [], error: String? = nil) -> ReconcileStatus {
        ReconcileStatus(complete: complete, permissionDenied: permissionDenied, error: error, finishedAt: 1)
    }

    private func status(complete: Bool = true, permissionDenied: [String] = [], error: String? = nil) -> ReconcileStatus {
        Self.status(complete: complete, permissionDenied: permissionDenied, error: error)
    }

    private var reconciles: [ReconcileRequest] {
        spy.reconciles.map { ReconcileRequest(complete: $0) }
    }

    func testRefreshShowsRefreshingAtTheStartAndStartsTheSearchAndTheReconcile() {
        let model = makeModel()
        model.refresh()
        XCTAssertTrue(model.isRefreshing)
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}")
        XCTAssertEqual(spy.searches.map(\.request), [.conversationsSearch(query: "")],
                       "the search runs at once")
        XCTAssertEqual(reconciles.count, 1, "one reconcile request to the daemon")
        XCTAssertTrue(spy.commands.isEmpty, "no shiibar-cc run")
    }

    /// No minimum display time: the result replaces `Refreshing…` as soon
    /// as both have finished.
    func testRefreshWaitsForBothAndShowsTheResultAtOnce() {
        let model = makeModel()
        model.refresh()
        spy.searches[0].completion(ok(resultJSON(["r1"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["r1"], "the result applies at once")
        XCTAssertTrue(model.isRefreshing, "the reconcile has not finished")
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}")
        reconciles[0].answerCompleteRound()
        XCTAssertFalse(model.isRefreshing, "both finished")
        XCTAssertEqual(model.messageText, "\u{2713} Refresh done")
    }

    func testRefreshWithOnlyTheReconcileFinishedStaysInFlight() {
        let model = makeModel()
        model.refresh()
        reconciles[0].answerCompleteRound()
        XCTAssertTrue(model.isRefreshing, "the search has not finished")
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}")
        spy.searches[0].completion(ok(resultJSON(["r1"])))
        XCTAssertFalse(model.isRefreshing)
        XCTAssertEqual(model.messageText, "\u{2713} Refresh done")
    }

    /// §4.6: a Refresh (from the button or ⌘R) while one runs starts
    /// nothing.
    func testRefreshIgnoresARefreshInFlight() {
        let model = makeModel()
        model.refresh()
        model.refresh()
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "r"), [.command]), .consumed)
        XCTAssertEqual(spy.searches.count, 1, "a Refresh during the run starts no search")
        XCTAssertEqual(reconciles.count, 1, "a Refresh during the run starts no reconcile")
        spy.searches[0].completion(ok(resultJSON(["r1"])))
        reconciles[0].answerCompleteRound()
        XCTAssertFalse(model.isRefreshing)
        model.refresh()
        XCTAssertEqual(reconciles.count, 2, "after the run, a Refresh starts again")
    }

    /// §9: the finished transient clears after 2 seconds, timed by the
    /// injected scheduler; a newer transient is not cleared by an older
    /// timer.
    func testRefreshResultClearsAfterTheDisplayTime() {
        let model = makeModel()
        model.refresh()
        spy.searches[0].completion(ok(resultJSON(["r1"])))
        reconciles[0].answerCompleteRound()
        XCTAssertEqual(model.messageText, "\u{2713} Refresh done")
        XCTAssertEqual(spy.scheduled.map(\.seconds), [2])
        spy.scheduled[0].action()
        XCTAssertNil(model.messageText)

        model.refresh()
        spy.searches[1].completion(ok(resultJSON(["r1"])))
        reconciles[1].answerFailedGather()
        XCTAssertEqual(model.messageText, "Refresh failed")
        model.refresh()
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}")
        spy.scheduled[1].action()
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}", "an older timer leaves a newer transient")
    }

    /// §4.6 "message line": `Refreshing…` shows over index progress and an
    /// error; the finished transient does not.
    func testRefreshingBeatsIndexProgressAndErrors() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.searchFor("zz")
        spy.searches[1].completion(failed)
        XCTAssertEqual(model.messageText, "Search failed")
        model.refresh()
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}", "over the error")
        model.surfaceDidHide(.popover)
        model.surfaceDidShow(.popover)
        spy.indexes[1].onLine(#"{"event":"start","total":4200,"full_build":true}"#)
        spy.indexes[1].onLine(#"{"event":"progress","done":340,"total":4200}"#)
        XCTAssertEqual(model.messageText, "Refreshing\u{2026}", "over the index progress")
        reconciles[0].answerCompleteRound()
        spy.searches[2].completion(ok(resultJSON(["a"])))
        XCTAssertFalse(model.isRefreshing)
        XCTAssertEqual(model.messageText, "Indexing 340 of 4,200\u{2026}", "the result does not beat the progress")
    }

    /// §4.6 table, as the model applies it: the transient, the TCC warning
    /// row (through the reconcile status handed on — §4.5), and `Search
    /// failed` from the search pipeline.
    func testRefreshOutcomes() {
        struct Case {
            let name: String
            let searchSucceeds: Bool
            let reconcile: ReconcileRequestOutcome
            let message: String?
        }
        let cases = [
            Case(name: "both succeed", searchSucceeds: true, reconcile: .answered(status()), message: "\u{2713} Refresh done"),
            Case(name: "incomplete round", searchSucceeds: true, reconcile: .answered(status(complete: false)),
                 message: "\u{2713} Refresh done"),
            Case(name: "reconcile TCC", searchSucceeds: true,
                 reconcile: .answered(status(complete: false, permissionDenied: ["iterm2"])), message: nil),
            Case(name: "gather fails", searchSucceeds: true,
                 reconcile: .answered(status(complete: false, error: "claude agents could not be run: not found")),
                 message: "Refresh failed"),
            Case(name: "no answer", searchSucceeds: true, reconcile: .failed, message: "Refresh failed"),
            Case(name: "search fails", searchSucceeds: false, reconcile: .answered(status()), message: "Search failed"),
            Case(name: "search fails, reconcile TCC", searchSucceeds: false,
                 reconcile: .answered(status(complete: false, permissionDenied: ["iterm2"])), message: "Search failed"),
            Case(name: "search fails, no answer", searchSucceeds: false, reconcile: .failed, message: "Search failed"),
        ]
        for c in cases {
            let model = makeModel()
            model.refresh()
            let result = c.searchSucceeds ? ok(resultJSON(["r1"])) : failed
            spy.searches[0].completion(result)
            spy.reconciles[0](c.reconcile)
            if case .answered(let status) = c.reconcile {
                XCTAssertEqual(spy.reconcileStatuses, [status], "\(c.name): the status reaches the warning row")
            } else {
                XCTAssertTrue(spy.reconcileStatuses.isEmpty, c.name)
            }
            XCTAssertEqual(spy.permissionDeniedCount, 0, "\(c.name): not the row verbs' lasting warning")
            XCTAssertFalse(model.isRefreshing, c.name)
            XCTAssertEqual(model.messageText, c.message, c.name)
        }
    }

    /// §4.5 "key operations": ⌘R runs the same Refresh as the header row's
    /// button (`MainSurfaceModel.refresh`) — with the search field focused,
    /// with the list focused, with the bottom pane open, and in the window.
    func testCommandRRunsTheSameRefreshAsTheButton() {
        struct Case {
            let name: String
            let surface: MainSurface
            let searchFieldFocused: Bool
            let paneOpen: Bool
        }
        let cases = [
            Case(name: "popover, search field", surface: .popover, searchFieldFocused: true, paneOpen: false),
            Case(name: "popover, list", surface: .popover, searchFieldFocused: false, paneOpen: false),
            Case(name: "popover, pane open", surface: .popover, searchFieldFocused: false, paneOpen: true),
            Case(name: "window, search field", surface: .window, searchFieldFocused: true, paneOpen: false),
        ]
        for c in cases {
            let model = makeModel()
            if c.surface == .popover {
                openPopover(model, delivering: ["a"])
            } else {
                model.layoutClicked(.right)
                model.windowDidBecomeKey()
                spy.indexes.last?.finish(succeeded: true)
                spy.searches.last?.completion(ok(resultJSON(["a"])))
            }
            if c.paneOpen { model.showPane(.conversation(sessionID: "a")) }
            let searchesBefore = spy.searches.count
            XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "r"), [.command], surface: c.surface,
                               searchFieldFocused: c.searchFieldFocused), .consumed, c.name)
            XCTAssertTrue(model.isRefreshing, c.name)
            XCTAssertEqual(model.messageText, "Refreshing\u{2026}", c.name)
            XCTAssertEqual(spy.searches.count, searchesBefore + 1, c.name)
            XCTAssertEqual(reconciles.count, 1, c.name)
            // Choosing the right layout brings a minimized bottom pane to
            // normal (§4.5 "pane layout": switching), so the window case
            // starts at normal; ⌘R itself leaves the step as it is.
            let expectedSize: PaneSize = (c.paneOpen || c.surface == .window) ? .normal : .minimized
            XCTAssertEqual(model.list.paneSize, expectedSize, "\(c.name): the pane stays")
        }
    }

    // MARK: - Surface form (§4.5 "surface form")

    func testSurfaceFormIsSavedAndReadBackOnlyByTheTwoButtons() {
        let model = makeModel()
        XCTAssertEqual(model.surfaceForm, .popover, "nothing stored: the popover form")
        var openInWindow = 0
        var openInPopover = 0
        model.onOpenInWindow = { openInWindow += 1 }
        model.onShowPopoverFromWindow = { openInPopover += 1 }

        model.openInWindowClicked()
        XCTAssertEqual(model.surfaceForm, .window)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.surfaceForm) as? String, "window",
                       "saved when it changes")
        XCTAssertEqual(openInWindow, 1)
        XCTAssertEqual(makeModel().surfaceForm, .window, "a new model reads the saved form")

        // Closing the window (every close path ends in `surfaceDidHide`)
        // and the other surface events leave the form alone.
        model.surfaceDidShow(.window)
        model.surfaceDidHide(.window)
        model.surfaceDidShow(.popover)
        model.surfaceDidHide(.popover)
        XCTAssertEqual(model.surfaceForm, .window)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.surfaceForm) as? String, "window")

        model.openInPopoverClicked()
        XCTAssertEqual(model.surfaceForm, .popover)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.surfaceForm) as? String, "popover")
        XCTAssertEqual(openInPopover, 1)
        XCTAssertEqual(makeModel().surfaceForm, .popover)
    }

    func testInvalidStoredSurfaceFormReadsAsThePopover() {
        for stored in ["sideways", 7, true] as [Any] {
            defaults.set(stored, forKey: MainSurfaceDefaultsKeys.surfaceForm)
            XCTAssertEqual(makeModel().surfaceForm, .popover, "\(stored)")
        }
        defaults.set("window", forKey: MainSurfaceDefaultsKeys.surfaceForm)
        XCTAssertEqual(makeModel().surfaceForm, .window)
    }

    /// §4.5 "window" / "global hotkey": after a tray click opens the window
    /// the search field takes focus; after the hotkey opens or raises it the
    /// list does; a tray click that raises it leaves the focus alone.
    func testFocusAfterOpeningOrRaisingTheWindow() {
        XCTAssertEqual(SurfaceToggleFocus.after(.openWindow, source: .trayClick), .initial)
        XCTAssertEqual(SurfaceToggleFocus.after(.openWindow, source: .hotKey), .list)
        XCTAssertEqual(SurfaceToggleFocus.after(.raiseWindow, source: .hotKey), .list)
        XCTAssertNil(SurfaceToggleFocus.after(.raiseWindow, source: .trayClick))
        XCTAssertEqual(SurfaceToggleFocus.after(.openPopover, source: .trayClick), .initial)
        XCTAssertEqual(SurfaceToggleFocus.after(.openPopover, source: .hotKey), .list)
        XCTAssertNil(SurfaceToggleFocus.after(.closeWindow, source: .trayClick))
        XCTAssertNil(SurfaceToggleFocus.after(.closeWindow, source: .hotKey))
        XCTAssertNil(SurfaceToggleFocus.after(.closePopover, source: .trayClick))
        XCTAssertNil(SurfaceToggleFocus.after(.closePopover, source: .hotKey))

        // What each request does in the window (rows shown).
        let model = makeModel()
        model.surfaceDidShow(.window)
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
        let search = model.searchFocusRequests[.window] ?? 0
        model.requestInitialFocus()
        XCTAssertEqual(model.searchFocusRequests[.window], search + 1, "initial: the search field")
        XCTAssertTrue(spy.focusListSurfaces.isEmpty)
        model.openedByHotKey()
        XCTAssertEqual(spy.focusListSurfaces, [.window], "hotkey: the list")
        XCTAssertEqual(model.searchFocusRequests[.window], search + 1)
        XCTAssertNil(model.list.selection, "the selection does not change (§8.66)")
    }

    func testRefreshRunsNothingWhileAnInputMethodComposes() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "r"), [.command], marked: true,
                           searchFieldFocused: true), .passThrough)
        XCTAssertFalse(model.isRefreshing)
        XCTAssertTrue(reconciles.isEmpty)
    }

    // MARK: - Opening a surface (§4.5 / §4.6)

    func testShowingRunsIndexThenSearchAndSelectsNothing() {
        let model = makeModel()
        openPopover(model, delivering: ["newest", "older"])
        XCTAssertEqual(spy.surfaceShownCount, 1, "the permission check re-runs on show")
        XCTAssertNil(model.list.selection, "no auto-select (§8.49)")
        XCTAssertTrue(spy.shows.isEmpty)
        XCTAssertEqual(model.list.layout, .bottom, "the popover is always the bottom layout")
    }

    func testFullBuildDisablesSearchShowsProgressAndHidesHistory() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.surfaceDidHide(.popover)
        model.surfaceDidShow(.popover)
        spy.indexes[1].onLine(#"{"event":"start","total":4200,"full_build":true}"#)
        spy.indexes[1].onLine(#"{"event":"progress","done":340,"total":4200}"#)
        XCTAssertTrue(model.list.isFullBuild)
        XCTAssertEqual(model.messageText, "Indexing 340 of 4,200\u{2026}")
        XCTAssertEqual(model.list.recentRows, [])
        XCTAssertNil(model.list.emptyStateText, "no empty line during a full build")
        model.searchFor("ab")
        XCTAssertEqual(spy.searches.count, 1, "Enter issues no search during a full build")
        XCTAssertNil(model.searchedQuery)
        spy.indexes[1].finish(succeeded: true)
        XCTAssertFalse(model.list.isFullBuild)
        XCTAssertNil(model.messageText)
        XCTAssertEqual(spy.searches.count, 2)
        XCTAssertEqual(spy.searches[1].request, .conversationsSearch(query: ""))
    }

    /// §4.6: an index run that is not a full build (any total) keeps the
    /// previous History, the selection, the pane, and the search field.
    func testIncrementalIndexRunKeepsHistorySelectionPaneAndSearchField() {
        for line in [
            #"{"event":"start","total":3,"full_build":false}"#,
            #"{"event":"start","total":4200}"#, // missing key = not a full build
        ] {
            let model = makeModel()
            openPopover(model, delivering: ["a", "b"])
            model.showPane(.conversation(sessionID: "b"))
            XCTAssertEqual(model.list.paneSize, .normal)
            let showsBefore = spy.shows.count
            model.surfaceDidHide(.popover)
            model.surfaceDidShow(.popover)
            spy.indexes[1].onLine(line)
            spy.indexes[1].onLine(#"{"event":"progress","done":1,"total":3}"#)
            XCTAssertFalse(model.list.isFullBuild, line)
            XCTAssertEqual(model.messageText, "Indexing 1 of 3\u{2026}", "progress still shows")
            XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"], "History stays: \(line)")
            XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "b"), line)
            XCTAssertEqual(model.list.paneSize, .normal, line)
            XCTAssertEqual(spy.shows.count, showsBefore, "the pane is not reloaded")
            spy.indexes[1].finish(succeeded: true)
            XCTAssertNil(model.messageText)
            XCTAssertEqual(spy.searches.count, 2, "the index is followed by a search")
            spy.searches[1].completion(ok(resultJSON(["a", "b"])))
            XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "b"))
            XCTAssertEqual(model.list.paneSize, .normal)
        }
    }

    func testEnterDuringIncrementalRunIsSearched() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.surfaceDidHide(.popover)
        model.surfaceDidShow(.popover)
        spy.indexes[1].onLine(#"{"event":"start","total":5,"full_build":false}"#)
        model.searchFor("ab")
        XCTAssertEqual(spy.searches.count, 2, "Enter during an incremental run is not dropped")
        XCTAssertEqual(spy.searches[1].request, .conversationsSearch(query: "ab"))
        // The index finishing re-runs the search with the same query.
        spy.indexes[1].finish(succeeded: true)
        XCTAssertEqual(spy.searches.last?.request, .conversationsSearch(query: "ab"))
        spy.searches.last?.completion(ok(resultJSON(["ab-hit"])))
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["ab-hit"])
    }

    func testLaterStartFollowsTheLatestFullBuildFlag() {
        // A relayed full build hands over to this process's own incremental
        // catch-up: the latest start decides (§4.4 "consumers draw the
        // latest line").
        let model = makeModel()
        model.surfaceDidShow(.popover)
        spy.indexes[0].onLine(#"{"event":"start","total":10,"full_build":true}"#)
        XCTAssertTrue(model.list.isFullBuild)
        spy.indexes[0].onLine(#"{"event":"start","total":0,"full_build":false}"#)
        XCTAssertFalse(model.list.isFullBuild)
    }

    func testIndexFailureShowsTheErrorAndKeepsHistory() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.surfaceDidHide(.popover)
        model.surfaceDidShow(.popover)
        spy.indexes[1].finish(succeeded: false)
        XCTAssertEqual(model.messageText, "Indexing failed")
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a"])
        XCTAssertEqual(spy.searches.count, 1)
    }

    func testWindowKeyReRunsIndexAndTheLayoutFollowsTheIcons() {
        let model = makeModel()
        model.layoutClicked(.right)
        model.windowDidBecomeKey()
        XCTAssertEqual(model.visibleSurface, .window)
        XCTAssertEqual(model.list.layout, .right)
        XCTAssertEqual(spy.indexes.count, 1)
        model.windowDidBecomeKey()
        XCTAssertEqual(spy.indexes.count, 2, "becoming key again re-runs index -> search")
        model.layoutClicked(.bottom)
        XCTAssertEqual(model.list.layout, .bottom)
    }

    // MARK: - Selection, pane, refetch

    func testRowClickLoadsTheConversationAndShowErrorsShowInThePane() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.showPane(.conversation(sessionID: "b"))
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "b")])
        spy.shows[0].reply(StubReply.notInIndex)
        XCTAssertEqual(model.paneLoadError, MainSurfaceModel.unavailableText)
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "b"], "the list stays")
    }

    func testRunningRowRemovalRefetchesHistoryNowAndAgainLater() {
        let model = makeModel()
        model.agentsUpdated([agent("iterm2:T1", session: "s1")])
        XCTAssertTrue(spy.searches.isEmpty)
        XCTAssertTrue(spy.scheduled.isEmpty)
        model.agentsUpdated([])
        XCTAssertEqual(spy.searches.count, 1, "a Running row disappearing re-runs the search (§4.6)")
        XCTAssertEqual(spy.scheduled.map(\.seconds), [2], "and schedules a second one 2 s later (§9)")
        spy.scheduled[0].action()
        XCTAssertEqual(spy.searches.count, 2, "the second refetch")
        XCTAssertEqual(spy.searches[1].request, .conversationsSearch(query: ""))
    }

    func testSecondRefetchShowsTheEndedConversationAsPast() {
        // The first refetch still sees the ending process alive (`live`);
        // the delayed one sees it ended.
        let model = makeModel()
        model.agentsUpdated([agent("iterm2:T1", session: "s1")])
        openPopover(model, delivering: [])
        model.agentsUpdated([])
        spy.searches[1].completion(ok(#"{"conversations":[\#(summaryJSON("s1", live: true))]}"#))
        XCTAssertFalse(model.list.recentRows[0].primaryButton.isEnabled, "live: disabled Jump")
        spy.scheduled[0].action()
        spy.searches[2].completion(ok(#"{"conversations":[\#(summaryJSON("s1", live: false))]}"#))
        XCTAssertEqual(model.list.recentRows[0].primaryButton.kind, .resume)
        XCTAssertTrue(model.list.recentRows[0].primaryButton.isEnabled)
    }

    func testANewerRemovalReplacesThePendingSecondRefetch() {
        let model = makeModel()
        model.agentsUpdated([agent("iterm2:T1", session: "s1"), agent("iterm2:T2", session: "s2")])
        model.agentsUpdated([agent("iterm2:T2", session: "s2")])
        model.agentsUpdated([])
        XCTAssertEqual(spy.searches.count, 2)
        XCTAssertEqual(spy.scheduled.count, 2)
        spy.scheduled[0].action()
        XCTAssertEqual(spy.searches.count, 2, "the replaced schedule does nothing")
        spy.scheduled[1].action()
        XCTAssertEqual(spy.searches.count, 3)
    }

    // MARK: - In-body hits (§4.6 "hit navigation")

    private func showJSON(_ id: String, texts: [String]) -> String {
        let messages = texts.enumerated().map { index, text in
            #"{"seq":\#(index),"role":"\#(index % 2 == 0 ? "user" : "assistant")","text":"\#(text)"}"#
        }
        return #"{"session_id":"\#(id)","cwd":"/Users/example/demo","title":"t","messages":[\#(messages.joined(separator: ","))]}"#
    }

    /// Open the popover, deliver `a` (for `query` when given), and open its
    /// bottom pane with `texts` as the conversation.
    private func openPane(_ model: MainSurfaceModel, query: String? = nil, texts: [String]) {
        openPopover(model, delivering: ["a"])
        if let query {
            model.searchFor(query)
            XCTAssertEqual(spy.searches.count, 2)
            spy.searches[1].completion(ok(resultJSON(["a"])))
        }
        model.showPane(.conversation(sessionID: "a"))
        XCTAssertEqual(spy.shows.last?.request, .conversationsShow(sessionID: "a"))
        spy.shows.last?.completion(showOK(showJSON("a", texts: texts)))
    }

    func testHitsAreComputedAfterShowStartingAtTheLatest() {
        let model = makeModel()
        openPane(model, query: "needle", texts: ["a needle here", "no match", "needle and needle"])
        XCTAssertEqual(model.hits.count, 3)
        XCTAssertEqual(model.hits.map(\.messageIndex), [0, 2, 2], "document order")
        XCTAssertEqual(model.currentHitIndex, 2, "the initial position is the latest hit")
        XCTAssertEqual(model.matchRow?.text, "Match 3 of 3", "N counts from the oldest hit as 1")
    }

    func testCommandGMovesThroughTheHits() {
        let model = makeModel()
        openPane(model, query: "needle", texts: ["needle one", "needle two", "needle three"])
        XCTAssertEqual(model.currentHitIndex, 2)
        let shiftG = ListKey.other(charactersIgnoringModifiers: "G") // shift-g arrives as "G"
        XCTAssertEqual(key(model, shiftG, [.command, .shift]), .consumed)
        XCTAssertEqual(model.currentHitIndex, 1, "⇧⌘G: toward older")
        XCTAssertEqual(model.matchRow?.text, "Match 2 of 3")
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "g"), [.command]), .consumed)
        XCTAssertEqual(model.currentHitIndex, 2, "⌘G: toward newer")
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "g"), [.command], searchFieldFocused: true),
                       .consumed, "⌘G works in both focus states")
        XCTAssertEqual(model.currentHitIndex, 0, "⌘G past the newest wraps to the oldest")
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 3")
    }

    // MARK: - Match row (§4.6 "hit navigation")

    /// The match row is there the whole time a search is active: empty
    /// with no selection and while the conversation loads, then `Match N
    /// of M`; absent while no search is active.
    func testTheMatchRowWhileSearching() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.paneBandClicked()
        XCTAssertNil(model.matchRow, "not searching")
        model.searchFor("needle")
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertEqual(model.matchRow, .empty, "no selection")
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertEqual(model.matchRow, .empty, "loading")
        spy.shows.last?.completion(showOK(showJSON("a", texts: ["a needle", "none", "needle again"])))
        XCTAssertEqual(model.matchRow, .matches(current: 2, total: 2))
        XCTAssertEqual(model.matchRow?.text, "Match 2 of 2")
        model.navigateToOlderHit()
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 2", "‹ moves the counter")
        model.query = ""
        model.submitSearch()
        XCTAssertNil(model.matchRow, "the search ended")
    }

    func testTheMatchRowSaysSoWhenTheMessagesHaveNoMatch() {
        let model = makeModel()
        openPane(model, query: "needle", texts: ["nothing", "here"])
        XCTAssertEqual(model.matchRow, .noMatches)
        XCTAssertEqual(model.matchRow?.text, "No matches in the messages")
    }

    func testTheMatchRowIsEmptyOnALoadError() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.searchFor("needle")
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        model.showPane(.conversation(sessionID: "a"))
        spy.shows.last?.completion(failed)
        XCTAssertNotNil(model.paneLoadError)
        XCTAssertEqual(model.matchRow, .empty)
    }

    /// A Running row's conversation the index does not have yet shows `No
    /// conversation to show`: the match row stays empty.
    func testTheMatchRowIsEmptyForARowWithNoConversationToShow() {
        let model = makeModel()
        openPopover(model, delivering: ["r"])
        model.agentsUpdated([agent("iterm2:A", session: "r")])
        model.searchFor("needle")
        spy.searches.last?.completion(ok(resultJSON(["r"])))
        model.showPane(.running(target: "iterm2:A"))
        spy.paneIndexes.last?.finish(succeeded: true)
        spy.shows.last?.completion(.reply(StubReply.notInIndex))
        XCTAssertTrue(model.paneShowsNoConversation)
        XCTAssertEqual(model.matchRow, .empty)
    }

    /// The hits, the counter and ⌘G follow the searched query, not the
    /// field's text (§4.6 "hit navigation").
    func testHitsFollowTheSearchedQuery() {
        let model = makeModel()
        openPane(model, texts: ["alpha beta", "beta"])
        XCTAssertTrue(model.hits.isEmpty, "no search: no hits")
        XCTAssertNil(model.matchRow, "no search: no match row")
        model.query = "beta"
        XCTAssertTrue(model.hits.isEmpty, "typing does not move the hits")
        model.submitSearch()
        XCTAssertEqual(model.hits.count, 2, "hits follow the search at once (no search round-trip)")
        XCTAssertEqual(model.matchRow?.text, "Match 2 of 2")
        model.query = "alpha"
        XCTAssertEqual(model.hits.count, 2, "the field's text does not count")
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "g"), [.command]), .consumed)
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 2", "⌘G moves through the searched query's hits")
        model.query = ""
        XCTAssertEqual(model.hits.count, 2)
        model.submitSearch()
        XCTAssertTrue(model.hits.isEmpty, "the search ended")
    }

    /// A 1-character query highlights every occurrence of the character.
    func testOneCharacterQueryHighlightsInTheBody() {
        let model = makeModel()
        openPane(model, query: "e", texts: ["one", "no match", "Eel"])
        XCTAssertEqual(model.hits, [
            ConversationHit(messageIndex: 0, start: 2, length: 1),
            ConversationHit(messageIndex: 2, start: 0, length: 1),
            ConversationHit(messageIndex: 2, start: 1, length: 1),
        ])
        XCTAssertEqual(model.matchRow?.text, "Match 3 of 3")
    }

    func testDecomposedImeQueryFindsComposedTextInTheBody() {
        let model = makeModel()
        openPane(model, query: navNFD, texts: ["see \(navNFC) here"])
        XCTAssertEqual(model.hits, [ConversationHit(messageIndex: 0, start: 4, length: 5)])
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 1")
    }

    // MARK: - Row verbs (§4.5 "action buttons" / §4.6 "bottom panel")

    /// Click a row (select only — §4.5 "row click") and return the bottom
    /// panel's buttons for it with the bottom pane minimized.
    private func panelButtons(_ model: MainSurfaceModel, selecting key: UnifiedRowKey,
                              file: StaticString = #filePath, line: UInt = #line) -> BottomPanelButtons? {
        model.rowClicked(key)
        XCTAssertEqual(model.list.paneSize, .minimized, "a row click keeps the pane minimized", file: file, line: line)
        let buttons = model.list.listBottomPanel?.buttons
        XCTAssertNotNil(buttons, "the bottom panel shows the selected row's buttons", file: file, line: line)
        return buttons
    }

    /// §4.5 "row click" / "bottom pane": a click only selects; a click on
    /// the minimized pane's band opens the pane at the normal step and
    /// loads the selected conversation, the same as ⌘↑ with list focus.
    /// The step is saved.
    func testRowClickSelectsAndTheBandClickOpensThePane() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        XCTAssertEqual(model.list.listBottomPanel, BottomPanelModel(hints: [.move], buttons: nil))
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertEqual(model.list.paneSize, .minimized)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"))
        XCTAssertTrue(spy.shows.isEmpty, "a click never opens (or loads) a minimized pane")
        XCTAssertEqual(spy.focusListSurfaces, [.popover], "a click moves focus to the list")
        XCTAssertEqual(BottomPanelModel.slots, [.branch, .primary])
        XCTAssertNotNil(model.list.listBottomPanel?.buttons)
        model.paneBandClicked()
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"))
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "a")])
        XCTAssertTrue(spy.commands.isEmpty, "opening the pane runs no command")
        XCTAssertEqual(defaults.string(forKey: MainSurfaceDefaultsKeys.bottomPaneSize), "normal")
        XCTAssertNotNil(model.list.listBottomPanel?.buttons, "the panel stays under the pane")

        // ⌘↑ with list focus does the same, from the same minimized start
        // (the band click above saved the normal step).
        defaults.startWithTheListOnly()
        let viaKey = makeModel()
        openPopover(viaKey, delivering: ["a", "b"])
        viaKey.rowClicked(.conversation(sessionID: "a"))
        XCTAssertEqual(key(viaKey, .upArrow, [.command]), .consumed)
        XCTAssertEqual(viaKey.list, model.list, "⌘↑ leaves the same state as the band click")
    }

    func testResumeSendsTheRequestAndClosesThePopoverOnSuccess() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        guard let buttons = panelButtons(model, selecting: .conversation(sessionID: "a")) else { return }
        model.buttonClicked(buttons.primary)
        XCTAssertEqual(spy.commands.map(\.request),
                       [.openResumeWindow(cwd: "/Users/example/demo", sessionID: "a", terminal: "apple-terminal", fork: false)])
        XCTAssertEqual(model.list.paneSize, .minimized, "a button never changes the pane")
        spy.commands[0].reply(StubReply.resume("opened"))
        XCTAssertEqual(spy.closePopoverCount, 1)
        XCTAssertEqual(spy.searches.count, 2, "a successful Resume re-runs the search")
    }

    func testBranchPassesForkAndJumpDoesNotRefetch() {
        let model = makeModel()
        model.agentsUpdated([agent("iterm2:T1", session: "s1")])
        openPopover(model, delivering: ["a"])
        guard let running = panelButtons(model, selecting: .running(target: "iterm2:T1")) else { return }
        model.buttonClicked(running.branch)
        XCTAssertEqual(spy.commands.last?.request,
                       .openResumeWindow(cwd: "/Users/example/demo", sessionID: "s1", terminal: "apple-terminal", fork: true))
        model.buttonClicked(running.primary)
        XCTAssertEqual(spy.commands.last?.request, .focus(target: "iterm2:T1"))
        let searchesBefore = spy.searches.count
        spy.commands.last?.reply(StubReply.focus("focused"))
        XCTAssertEqual(spy.searches.count, searchesBefore, "Jump never re-runs the search")
        XCTAssertEqual(spy.closePopoverCount, 1)
    }

    func testFailureOutcomesKeepThePopoverOpen() {
        struct Case {
            let name: String
            let reply: DaemonReply
            let jump: Bool
            let expectedMessage: String?
            let expectedPermissionDenied: Int
        }
        let cases = [
            Case(name: "Jump not_found", reply: .reply(StubReply.focus("not_found")), jump: true,
                 expectedMessage: nil, expectedPermissionDenied: 0),
            Case(name: "Jump not_jumpable", reply: .reply(StubReply.focus("not_jumpable")), jump: true,
                 expectedMessage: nil, expectedPermissionDenied: 0),
            Case(name: "Jump permission_denied", reply: .reply(StubReply.focus("permission_denied")), jump: true,
                 expectedMessage: nil, expectedPermissionDenied: 1),
            Case(name: "Jump error response", reply: .failure(.errorResponse("osascript failed")), jump: true,
                 expectedMessage: "Jump failed", expectedPermissionDenied: 0),
            Case(name: "Jump without a daemon", reply: failed, jump: true,
                 expectedMessage: "Jump failed", expectedPermissionDenied: 0),
            Case(name: "Jump unreadable", reply: .reply("not json"), jump: true,
                 expectedMessage: "Jump failed", expectedPermissionDenied: 0),
            Case(name: "Resume error response", reply: .failure(.errorResponse("cwd does not exist")), jump: false,
                 expectedMessage: "Resume failed", expectedPermissionDenied: 0),
            Case(name: "Resume without a daemon", reply: failed, jump: false,
                 expectedMessage: "Resume failed", expectedPermissionDenied: 0),
            Case(name: "Resume permission_denied", reply: .reply(StubReply.resume("permission_denied")), jump: false,
                 expectedMessage: nil, expectedPermissionDenied: 1),
        ]
        for testCase in cases {
            let model = makeModel()
            model.agentsUpdated([agent("iterm2:T1", session: "s1")])
            openPopover(model, delivering: ["a"])
            let key: UnifiedRowKey = testCase.jump ? .running(target: "iterm2:T1") : .conversation(sessionID: "a")
            guard let buttons = panelButtons(model, selecting: key) else { return }
            model.buttonClicked(buttons.primary)
            spy.commands[0].completion(testCase.reply)
            XCTAssertEqual(spy.closePopoverCount, 0, testCase.name)
            XCTAssertEqual(model.messageText, testCase.expectedMessage, testCase.name)
            XCTAssertEqual(spy.permissionDeniedCount, testCase.expectedPermissionDenied, testCase.name)
        }
    }

    func testSuccessInTheWindowDoesNotClosePopover() {
        let model = makeModel()
        model.windowDidBecomeKey()
        spy.indexes[0].finish(succeeded: true)
        spy.searches[0].completion(ok(resultJSON(["a"])))
        guard let buttons = panelButtons(model, selecting: .conversation(sessionID: "a")) else { return }
        model.buttonClicked(buttons.primary)
        spy.commands[0].reply(StubReply.resume("opened"))
        XCTAssertEqual(spy.closePopoverCount, 0)
    }

    func testDisabledButtonRunsNothing() {
        let model = makeModel()
        model.surfaceDidShow(.popover)
        spy.indexes[0].finish(succeeded: true)
        spy.searches[0].completion(ok(#"{"conversations":[\#(summaryJSON("x", cwd: nil))]}"#))
        guard let buttons = panelButtons(model, selecting: .conversation(sessionID: "x")) else { return }
        XCTAssertFalse(buttons.primary.isEnabled)
        XCTAssertFalse(buttons.branch.isEnabled)
        model.buttonClicked(buttons.primary)
        model.buttonClicked(buttons.branch)
        XCTAssertTrue(spy.commands.isEmpty)
    }

    /// §4.5 "action buttons" / "key operations" / "row double-click": the
    /// Running row of a session the app cannot jump to has a disabled Jump
    /// (with the untracked-terminal tooltip) and an enabled Branch. Enter
    /// and a double-click run no command; they move focus to the
    /// conversation pane, opening a minimized bottom pane first.
    func testARowThatCannotJumpShowsItsConversationInsteadOfJumping() {
        let target = "process:48213"
        let popover = makeModel()
        popover.agentsUpdated([agent(target, session: "sp")])
        openPopover(popover, delivering: ["a"])
        guard let buttons = panelButtons(popover, selecting: .running(target: target)) else { return }
        XCTAssertFalse(buttons.primary.isEnabled)
        XCTAssertEqual(buttons.primary.kind, .jump)
        XCTAssertEqual(buttons.primary.tooltip, "Running in a terminal Shiibar CC can't drive")
        XCTAssertTrue(buttons.branch.isEnabled)
        popover.buttonClicked(buttons.primary)
        XCTAssertTrue(spy.commands.isEmpty, "the disabled Jump runs nothing")
        let paneFocus = popover.paneFocusRequests[.popover] ?? 0
        XCTAssertTrue(spy.paneIndexes.isEmpty)
        XCTAssertEqual(key(popover, .returnKey), .consumed)
        XCTAssertEqual(popover.list.paneSize, .normal, "Enter opens the minimized pane")
        XCTAssertEqual(spy.paneIndexes.count, 1, "the Running row's conversation starts loading (index first)")
        XCTAssertEqual(popover.paneFocusRequests[.popover], paneFocus + 1)
        XCTAssertEqual(key(popover, .returnKey), .consumed)
        XCTAssertEqual(popover.list.paneSize, .normal, "an open pane stays")
        XCTAssertEqual(popover.paneFocusRequests[.popover], paneFocus + 2, "Enter moves focus to the pane again")
        XCTAssertEqual(spy.paneIndexes.count, 1, "the shown conversation is not loaded again")
        XCTAssertTrue(spy.commands.isEmpty, "Enter never runs Jump")
        XCTAssertEqual(key(popover, .returnKey, [.command]), .consumed)
        XCTAssertEqual(spy.commands.map(\.request),
                       [.openResumeWindow(cwd: "/Users/example/demo", sessionID: "sp", terminal: "apple-terminal", fork: true)],
                       "⌘Enter still runs Branch")

        for viaDoubleClick in [false, true] {
            spy.commands = []
            let window = makeModel()
            window.layoutClicked(.right)
            window.windowDidBecomeKey()
            spy.indexes.last?.finish(succeeded: true)
            spy.searches.last?.completion(ok(resultJSON(["a"])))
            window.agentsUpdated([agent(target, session: "sp")])
            let windowPaneFocus = window.paneFocusRequests[.window] ?? 0
            if viaDoubleClick {
                for count in [1, 2] {
                    window.pointerDown(surface: .window, surfaceWasKey: true,
                                       clickCount: count, pressedAt: 100 + Double(count) * 0.1)
                    window.rowClicked(.running(target: target))
                }
            } else {
                window.rowClicked(.running(target: target))
                XCTAssertEqual(key(window, .returnKey, surface: .window), .consumed)
            }
            let name = viaDoubleClick ? "double-click" : "Enter"
            XCTAssertEqual(window.paneFocusRequests[.window], windowPaneFocus + 1,
                           "\(name): the right layout moves focus to the conversation pane")
            XCTAssertEqual(window.list.selection?.key, .running(target: target), name)
            XCTAssertTrue(spy.commands.isEmpty, "\(name): runs no command")
        }
    }

    // MARK: - Keys (§4.5)

    private func key(
        _ model: MainSurfaceModel, _ key: ListKey, _ modifiers: ListKeyModifiers = [],
        surface: MainSurface = .popover, marked: Bool = false, searchFieldFocused: Bool = false
    ) -> MainSurfaceModel.KeyRouting {
        model.handleKey(key: key, modifiers: modifiers, surface: surface,
                        hasMarkedText: marked, searchFieldFocused: searchFieldFocused)
    }

    func testKeyRouting() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        XCTAssertEqual(key(model, .escape, surface: .window), .consumed,
                       "Esc in the window is consumed (it must not clear the search field)")
        XCTAssertEqual(spy.closePopoverCount, 0)
        XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed)
        XCTAssertEqual(spy.closePopoverCount, 1)
        XCTAssertEqual(key(model, .downArrow, marked: true, searchFieldFocused: true), .passThrough,
                       "marked text: the input method gets every key")
        XCTAssertEqual(key(model, .returnKey, marked: true, searchFieldFocused: true), .passThrough)
        XCTAssertNil(model.list.selection)
        XCTAssertTrue(spy.focusListSurfaces.isEmpty)
        XCTAssertEqual(key(model, .rightArrow, searchFieldFocused: true), .passThrough, "→ moves the caret")
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "x"), searchFieldFocused: true), .passThrough)
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "c"), [.command]), .passThrough,
                       "⌘C belongs to the pane")
        XCTAssertEqual(key(model, .returnKey, [.command, .shift]), .passThrough, "⇧⌘Enter is not assigned")
    }

    /// §4.5 "key operations": in the search field ↑ / ↓ and Enter work on
    /// the search and ⌘Enter does nothing — no row moves and no verb runs;
    /// with list focus the same keys act on the list.
    func testRowKeysInTheSearchFieldLeaveTheList() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.rowClicked(.conversation(sessionID: "a"))
        spy.focusListSurfaces = []
        XCTAssertEqual(key(model, .returnKey, [.command], searchFieldFocused: true), .consumed)
        XCTAssertEqual(key(model, .returnKey, searchFieldFocused: true), .consumed)
        XCTAssertEqual(key(model, .downArrow, searchFieldFocused: true), .consumed)
        XCTAssertEqual(key(model, .upArrow, searchFieldFocused: true), .consumed)
        XCTAssertTrue(spy.commands.isEmpty, "no verb runs from the search field")
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"), "the selection stays")
        XCTAssertTrue(spy.focusListSurfaces.isEmpty, "the focus stays in the search field")
        XCTAssertTrue(model.list.isSearchFieldFocused)
        // With list focus, the keys act on the list.
        XCTAssertEqual(key(model, .downArrow), .consumed)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "b"))
        XCTAssertEqual(key(model, .returnKey), .consumed)
        XCTAssertEqual(spy.commands.last?.request,
                       .openResumeWindow(cwd: "/Users/example/demo", sessionID: "b", terminal: "apple-terminal", fork: false))
        XCTAssertEqual(key(model, .returnKey, [.command]), .consumed)
        XCTAssertEqual(spy.commands.last?.request,
                       .openResumeWindow(cwd: "/Users/example/demo", sessionID: "b", terminal: "apple-terminal", fork: true))
        XCTAssertEqual(spy.commands.count, 2)
    }

    /// §4.5 "global hotkey" / §8.66: opened by the hotkey, the list takes
    /// focus on the shown surface and the selection stays as it is (none
    /// stays none; a selected row stays selected); with no rows the search
    /// field does. An open pane does not change that.
    func testOpenedByHotKeyFocusesTheListWithoutSelecting() {
        let empty = makeModel()
        openPopover(empty, delivering: [])
        let searchRequests = empty.searchFocusRequests[.popover] ?? 0
        empty.openedByHotKey()
        XCTAssertEqual(empty.searchFocusRequests[.popover] ?? 0, searchRequests + 1, "no rows: the search field")
        XCTAssertTrue(spy.focusListSurfaces.isEmpty)

        let withRows = makeModel()
        openPopover(withRows, delivering: ["a", "b"])
        withRows.openedByHotKey()
        XCTAssertNil(withRows.list.selection, "no selection stays no selection")
        XCTAssertEqual(spy.focusListSurfaces, [.popover])
        XCTAssertTrue(spy.commands.isEmpty, "never runs a verb")
        withRows.rowClicked(.conversation(sessionID: "b"))
        withRows.openedByHotKey()
        XCTAssertEqual(withRows.list.selection?.key, .conversation(sessionID: "b"), "a selection does not change")

        withRows.showPane(.conversation(sessionID: "b"))
        let paneRequests = withRows.paneFocusRequests[.popover] ?? 0
        spy.focusListSurfaces.removeAll()
        withRows.openedByHotKey()
        XCTAssertEqual(withRows.list.paneSize, .normal, "the pane stays open")
        XCTAssertEqual(spy.focusListSurfaces, [.popover])
        XCTAssertEqual(withRows.paneFocusRequests[.popover] ?? 0, paneRequests)
    }

    /// §4.5 "popover" / "window": after `Open in window` (popover -> window)
    /// and `Open in popover` (window -> popover), the surface just shown
    /// gets the same focus as an ordinary open: the search field, with or
    /// without a selection. The window's layout and the pane's step do not
    /// change that.
    func testOpenedBySurfaceSwitchFocusRuleInBothDirections() {
        enum Direction { case toWindow, toPopover }
        struct Case {
            let direction: Direction
            let windowLayout: PaneLayout
            let selected: Bool
            let paneOpen: Bool
        }
        var cases: [Case] = []
        for direction in [Direction.toWindow, .toPopover] {
            for windowLayout in [PaneLayout.bottom, .right] {
                cases.append(Case(direction: direction, windowLayout: windowLayout, selected: true, paneOpen: false))
                cases.append(Case(direction: direction, windowLayout: windowLayout, selected: false, paneOpen: false))
                cases.append(Case(direction: direction, windowLayout: windowLayout, selected: true, paneOpen: true))
            }
        }
        let row = UnifiedRowKey.conversation(sessionID: "b")
        for testCase in cases {
            let name = "\(testCase)"
            let model = makeModel()
            model.layoutClicked(testCase.windowLayout)
            let from: MainSurface = testCase.direction == .toWindow ? .popover : .window
            let to: MainSurface = testCase.direction == .toWindow ? .window : .popover
            model.surfaceDidShow(from)
            spy.indexes.last?.finish(succeeded: true)
            spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
            if testCase.selected {
                if testCase.paneOpen {
                    model.showPane(row)
                } else {
                    model.rowClicked(row)
                }
            }
            // The switch: the old surface hides, the new one shows, then
            // the controller asks for the switch's focus.
            model.surfaceDidHide(from)
            model.surfaceDidShow(to)
            let search = model.searchFocusRequests[to] ?? 0
            let pane = model.paneFocusRequests[to] ?? 0
            // A row click focuses the list itself; count only the switch's.
            spy.focusListSurfaces.removeAll()
            model.openedBySurfaceSwitch()
            XCTAssertEqual(model.list.selection?.key, testCase.selected ? row : nil, "\(name): the selection stays")
            XCTAssertEqual(model.paneFocusRequests[to] ?? 0, pane, name)
            XCTAssertTrue(spy.focusListSurfaces.isEmpty, name)
            XCTAssertEqual(model.searchFocusRequests[to] ?? 0, search + 1, name)
        }
    }

    /// §4.5 "key operations" / §8.66: with list focus and no selection,
    /// Enter selects the first row (as Enter in the search field does) and
    /// ⌘Enter does nothing; with a selection, Enter / ⌘Enter do nothing
    /// while the button is disabled.
    func testListEnterWithoutSelectionSelectsTheFirstRowAndDisabledButtonsDoNothing() {
        let model = makeModel()
        model.surfaceDidShow(.popover)
        spy.indexes[0].finish(succeeded: true)
        spy.searches[0].completion(ok(#"{"conversations":[\#(summaryJSON("x", cwd: nil))]}"#))
        XCTAssertEqual(key(model, .returnKey, [.command]), .consumed)
        XCTAssertNil(model.list.selection, "⌘Enter without a selection does nothing")
        let scrolls = model.scrollSelectionRequest
        XCTAssertEqual(key(model, .returnKey), .consumed)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "x"), "Enter selects the first row")
        XCTAssertEqual(model.scrollSelectionRequest, scrolls + 1)
        XCTAssertEqual(key(model, .returnKey), .consumed)
        XCTAssertEqual(key(model, .returnKey, [.command]), .consumed)
        XCTAssertTrue(spy.commands.isEmpty)

        let empty = makeModel()
        openPopover(empty, delivering: [])
        XCTAssertEqual(key(empty, .returnKey), .consumed)
        XCTAssertNil(empty.list.selection, "no rows: nothing")
    }

    /// §4.5: typing with list focus does nothing — the key is not assigned,
    /// so it passes on to the focused view; it never reaches the search
    /// field. Space goes to the conversation pane while one is shown.
    func testTypingWithListFocusPassesThroughWithoutEffect() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.rowClicked(.conversation(sessionID: "a"))
        let searchFocus = model.searchFocusRequests[.popover] ?? 0
        for typed in [ListKey.other(charactersIgnoringModifiers: "t"), .other(charactersIgnoringModifiers: " "), .delete] {
            XCTAssertEqual(key(model, typed), .passThrough, "\(typed)")
        }
        XCTAssertEqual(model.searchFocusRequests[.popover] ?? 0, searchFocus, "the search field does not take focus")
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"))
        XCTAssertEqual(model.query, "")
        model.showPane(.conversation(sessionID: "a"))
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: " ")), .passToConversationPane,
                       "an open pane: Space scrolls the conversation")
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(model.searchFocusRequests[.popover] ?? 0, searchFocus)

        let window = makeModel()
        window.layoutClicked(.right)
        window.windowDidBecomeKey()
        let windowSearchFocus = window.searchFocusRequests[.window] ?? 0
        XCTAssertEqual(key(window, .other(charactersIgnoringModifiers: "t"), surface: .window), .passThrough)
        XCTAssertEqual(window.searchFocusRequests[.window] ?? 0, windowSearchFocus)
    }

    /// §4.5 "bottom pane": ⌘↑ / ⌘↓ with list focus step the bottom pane
    /// (minimized -> normal -> maximized and back); the focus stays on the
    /// list, and minimizing moves a focus in the pane back to it. → / ←
    /// do nothing. ↑ / ↓ move the selection with the pane open; Space,
    /// Page Up and Page Down scroll the conversation.
    func testCommandArrowsStepTheBottomPane() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertEqual(key(model, .rightArrow), .consumed)
        XCTAssertEqual(key(model, .leftArrow), .consumed)
        XCTAssertEqual(model.list.paneSize, .minimized, "→ / ← do nothing")
        XCTAssertTrue(spy.shows.isEmpty)
        let paneFocus = model.paneFocusRequests[.popover] ?? 0
        XCTAssertEqual(key(model, .upArrow, [.command]), .consumed)
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "a")])
        XCTAssertEqual(model.paneFocusRequests[.popover] ?? 0, paneFocus, "the list keeps the focus")
        XCTAssertEqual(key(model, .upArrow, [.command]), .consumed)
        XCTAssertEqual(model.list.paneSize, .maximized)
        XCTAssertEqual(key(model, .upArrow, [.command]), .consumed)
        XCTAssertEqual(model.list.paneSize, .maximized, "maximized: nothing above")
        XCTAssertEqual(defaults.string(forKey: MainSurfaceDefaultsKeys.bottomPaneSize), "maximized")
        XCTAssertEqual(key(model, .downArrow, [.command]), .consumed)
        XCTAssertEqual(model.list.paneSize, .normal)

        XCTAssertEqual(key(model, .downArrow), .consumed)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "b"), "↓ moves the selection")
        XCTAssertEqual(spy.shows.last?.request, .conversationsShow(sessionID: "b"))
        for scroll in [" ", "\u{F72C}", "\u{F72D}"] {
            XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: scroll)), .passToConversationPane, scroll)
        }

        let focusList = spy.focusListSurfaces.count
        XCTAssertEqual(key(model, .downArrow, [.command]), .consumed)
        XCTAssertEqual(model.list.paneSize, .minimized)
        XCTAssertEqual(spy.focusListSurfaces.count, focusList + 1, "minimized: the focus is the list")
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: " ")), .passThrough,
                       "no pane on screen: Space is not assigned")
        XCTAssertEqual(defaults.string(forKey: MainSurfaceDefaultsKeys.bottomPaneSize), "minimized")
    }

    /// The right layout has no steps: ⌘↑ / ⌘↓ do nothing there.
    func testCommandArrowsDoNothingInTheRightLayout() {
        let model = makeModel()
        model.layoutClicked(.right)
        model.windowDidBecomeKey()
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
        model.rowClicked(.conversation(sessionID: "a"))
        let size = model.list.paneSize
        XCTAssertEqual(key(model, .upArrow, [.command], surface: .window), .consumed)
        XCTAssertEqual(key(model, .downArrow, [.command], surface: .window), .consumed)
        XCTAssertEqual(model.list.paneSize, size)
    }

    /// The title row's step control, a double click on the title row, and
    /// the band's click, double click and drag (§4.5 "bottom pane"). The
    /// step and the height are saved.
    func testBottomPaneMouseOperations() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        model.paneBandClicked()
        XCTAssertEqual(model.list.paneSize, .normal, "a band click opens the minimized pane")
        model.paneBandClicked()
        XCTAssertEqual(model.list.paneSize, .normal, "a band click on an open pane does nothing")
        model.paneStepClicked(.maximized)
        XCTAssertEqual(model.list.paneSize, .maximized)
        model.paneStepClicked(.normal)
        XCTAssertEqual(model.list.paneSize, .normal)
        model.paneTitleDoubleClicked()
        XCTAssertEqual(model.list.paneSize, .maximized, "double click on the title row: maximize")
        model.paneTitleDoubleClicked()
        XCTAssertEqual(model.list.paneSize, .normal, "and restore")
        model.paneStepClicked(.minimized)
        XCTAssertEqual(model.list.paneSize, .minimized)

        XCTAssertEqual(model.bottomPaneFraction, BottomPane.defaultFraction)
        model.paneBandReleased(height: 200, area: 500, minimumHeight: 50)
        XCTAssertEqual(model.list.paneSize, .normal, "the drag stops where it was released")
        XCTAssertEqual(model.bottomPaneFraction, 0.4)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.bottomPaneFraction) as? Double, 0.4)
        model.paneBandReleased(height: 60, area: 500, minimumHeight: 50)
        XCTAssertEqual(model.list.paneSize, .minimized, "near the bottom: minimized")
        XCTAssertEqual(model.bottomPaneFraction, 0.4, "the height is kept for the next open")
        model.paneBandReleased(height: 490, area: 500, minimumHeight: 50)
        XCTAssertEqual(model.list.paneSize, .maximized, "near the top: maximized")
        model.paneBandDoubleClicked()
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(model.bottomPaneFraction, BottomPane.defaultFraction, "double click: the default height")
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.bottomPaneFraction) as? Double,
                       BottomPane.defaultFraction)
    }

    /// The title row's step control (§4.5 "bottom pane"): a segment sets
    /// its step directly from any step, Normal at the remembered height;
    /// the current step's segment does nothing.
    func testPaneStepControlSetsTheStepDirectly() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        model.paneBandReleased(height: 200, area: 500, minimumHeight: 50)
        XCTAssertEqual(model.bottomPaneFraction, 0.4)
        let steps: [PaneSize] = [.minimized, .normal, .maximized]
        for from in steps {
            for to in steps {
                model.paneStepClicked(from)
                XCTAssertEqual(model.list.paneSize, from)
                defaults.removeObject(forKey: MainSurfaceDefaultsKeys.bottomPaneSize)
                model.paneStepClicked(to)
                XCTAssertEqual(model.list.paneSize, to, "\(from) -> \(to)")
                if from == to {
                    XCTAssertNil(defaults.object(forKey: MainSurfaceDefaultsKeys.bottomPaneSize),
                                 "\(from): the current step's segment does nothing")
                } else {
                    XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.bottomPaneSize) as? String,
                                   to.rawValue, "\(from) -> \(to)")
                }
                XCTAssertEqual(model.bottomPaneFraction, 0.4, "the remembered height stays")
            }
        }
    }

    /// The layout choice, the step and the height are read back at launch.
    func testPaneLayoutStepAndHeightAreReadBack() {
        defaults.set("right", forKey: MainSurfaceDefaultsKeys.paneLayout)
        defaults.set("maximized", forKey: MainSurfaceDefaultsKeys.bottomPaneSize)
        defaults.set(0.3, forKey: MainSurfaceDefaultsKeys.bottomPaneFraction)
        let model = makeModel()
        XCTAssertEqual(model.windowLayout, .right)
        XCTAssertEqual(model.list.paneSize, .maximized)
        XCTAssertEqual(model.bottomPaneFraction, 0.3)
        XCTAssertEqual(model.layout(of: .popover), .bottom, "the popover is always the bottom layout")
        XCTAssertEqual(model.layout(of: .window), .right)

        let fresh = InMemoryDefaults()
        defaults = fresh
        let unset = makeModel()
        XCTAssertEqual(unset.windowLayout, .right, "the window's default")
        XCTAssertEqual(unset.list.paneSize, .normal)
        XCTAssertEqual(unset.bottomPaneFraction, BottomPane.defaultFraction)
    }

    /// The window's layout icons (§4.5 "pane layout"): saved at once; the
    /// window shows the new layout at once; picking the right layout opens
    /// a minimized bottom pane.
    func testLayoutIconsSwitchTheWindow() {
        let model = makeModel()
        var reported: [PaneLayout] = []
        model.onWindowLayoutChanged = { reported.append($0) }
        model.windowDidBecomeKey()
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertEqual(model.list.layout, .bottom)
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertTrue(spy.shows.isEmpty)
        model.layoutClicked(.right)
        XCTAssertEqual(model.list.layout, .right)
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "a")])
        XCTAssertEqual(defaults.string(forKey: MainSurfaceDefaultsKeys.paneLayout), "right")
        model.layoutClicked(.right)
        XCTAssertEqual(reported, [.right], "the same icon again changes nothing")
        model.layoutClicked(.bottom)
        XCTAssertEqual(model.list.layout, .bottom)
        XCTAssertEqual(model.list.paneSize, .normal, "the conversation stays on screen")
        XCTAssertEqual(reported, [.right, .bottom])
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"))
    }

    /// The focus location reported by the AppKit layer is recorded; a
    /// report from the surface that is not on screen is ignored. While the
    /// search field has focus the key hints are `↩ Search` / `↑↓ History`,
    /// the bottom panel's buttons are hidden and the selection is inactive
    /// (§4.5 "key hints", "row selection", §4.6 "bottom panel"); back on
    /// the list, all three return.
    func testSearchFieldFocusReportsSwitchHintsButtonsAndSelectionLook() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertEqual(model.list.footerHints, [.move])
        XCTAssertNotNil(model.list.listBottomPanel?.buttons)
        XCTAssertTrue(model.list.isSelectionActive)
        model.searchFieldFocusChanged(surface: .popover, focused: true)
        XCTAssertTrue(model.list.isSearchFieldFocused)
        XCTAssertEqual(model.list.footerHints, [.search, .history, .list])
        XCTAssertEqual(model.list.listBottomPanel?.hints, [.search, .history, .list])
        XCTAssertNil(model.list.listBottomPanel?.buttons, "the buttons hide while the search field has focus")
        XCTAssertFalse(model.list.isSelectionActive, "the selection takes the unemphasized color")
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"), "the selection stays")
        model.searchFieldFocusChanged(surface: .window, focused: false)
        XCTAssertTrue(model.list.isSearchFieldFocused, "the hidden window's report is ignored")
        // A key event carries the live focus location too.
        XCTAssertEqual(key(model, .leftArrow, surface: .window, searchFieldFocused: false), .consumed)
        XCTAssertFalse(model.list.isSearchFieldFocused)
        XCTAssertEqual(model.list.footerHints, [.move])
        XCTAssertNotNil(model.list.listBottomPanel?.buttons)
        XCTAssertTrue(model.list.isSelectionActive)
    }

    /// §4.5 "row click": clicking the selected row keeps it selected and
    /// moves focus to the list.
    func testClickOnTheSelectedRowKeepsIt() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        model.pointerDown(surface: .popover, surfaceWasKey: true, clickCount: 1)
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"))
        XCTAssertNotNil(model.list.listBottomPanel?.buttons)
        XCTAssertEqual(spy.focusListSurfaces, [.popover, .popover], "each click moves focus to the list")
    }

    /// §4.5 "click on the list's empty space": it deselects, except when
    /// the surface was not key at the press (that click only makes it key).
    /// The press snapshot decides, even when the surface became key before
    /// the click's action.
    func testListBackgroundClickUsesThePressSnapshot() {
        for surfaceWasKey in [true, false] {
            let name = "key at the press: \(surfaceWasKey)"
            let model = makeModel()
            openPopover(model, delivering: ["a", "b"])
            model.rowClicked(.conversation(sessionID: "a"))
            model.surfaceKeyChanged(surface: .popover, isKey: surfaceWasKey)
            model.pointerDown(surface: .popover, surfaceWasKey: surfaceWasKey)
            model.surfaceKeyChanged(surface: .popover, isKey: true)
            model.listBackgroundClicked()
            XCTAssertEqual(model.list.selection?.key, surfaceWasKey ? nil : .conversation(sessionID: "a"), name)
            XCTAssertEqual(spy.closePopoverCount, 0, "\(name): the popover stays open")
        }
    }

    /// §4.5 "key operations", Esc: in the list the first Esc deselects and,
    /// with no selection, closes the popover (nothing in the window). In the
    /// search field Esc clears the text first, focus staying there, and
    /// with an empty field acts as in the list.
    func testEscapeDeselectsThenCloses() {
        for surface in [MainSurface.popover, .window] {
            let model = makeModel()
            if surface == .popover {
                openPopover(model, delivering: ["a"])
            } else {
                model.windowDidBecomeKey()
                spy.indexes[0].finish(succeeded: true)
                spy.searches[0].completion(ok(resultJSON(["a"])))
            }
            let closes = spy.closePopoverCount
            model.query = "a"
            model.rowClicked(.conversation(sessionID: "a"))
            XCTAssertEqual(key(model, .escape, surface: surface, searchFieldFocused: true), .consumed)
            XCTAssertEqual(model.query, "", "\(surface): Esc clears the text")
            XCTAssertNotNil(model.list.selection, "\(surface): the text goes first")
            XCTAssertEqual(key(model, .escape, surface: surface, searchFieldFocused: true), .consumed)
            XCTAssertNil(model.list.selection, "\(surface): then Esc deselects")
            XCTAssertEqual(spy.closePopoverCount, closes, "\(surface): not closed yet")
            XCTAssertEqual(key(model, .escape, surface: surface, searchFieldFocused: false), .consumed)
            XCTAssertEqual(spy.closePopoverCount, closes + (surface == .popover ? 1 : 0), "\(surface)")
        }
    }

    /// §4.5 "row double-click" through the model: a double-click runs Jump
    /// (Running row) or Resume (History row) with the spy, in the popover and
    /// in the window, from any row look; the selection stays.
    func testDoubleClickRunsJumpOrResume() {
        struct Case {
            let name: String
            let surface: MainSurface
            let key: UnifiedRowKey
            let expected: DaemonRequest
        }
        let cases = [
            Case(name: "popover, Running", surface: .popover, key: .running(target: "iterm2:T1"),
                 expected: .focus(target: "iterm2:T1")),
            Case(name: "popover, History", surface: .popover, key: .conversation(sessionID: "a"),
                 expected: .openResumeWindow(cwd: "/Users/example/demo", sessionID: "a", terminal: "apple-terminal", fork: false)),
            Case(name: "window, History", surface: .window, key: .conversation(sessionID: "a"),
                 expected: .openResumeWindow(cwd: "/Users/example/demo", sessionID: "a", terminal: "apple-terminal", fork: false)),
        ]
        for testCase in cases {
            for preselect in [false, true] {
                let name = "\(testCase.name), preselected: \(preselect)"
                let model = makeModel()
                model.agentsUpdated([agent("iterm2:T1", session: "s1")])
                if testCase.surface == .popover {
                    openPopover(model, delivering: ["a"])
                } else {
                    model.windowDidBecomeKey()
                    spy.indexes[0].finish(succeeded: true)
                    spy.searches[0].completion(ok(resultJSON(["a"])))
                }
                if preselect { model.rowClicked(testCase.key) }
                spy.focusListSurfaces = []
                model.pointerDown(surface: testCase.surface, surfaceWasKey: true,
                                  clickCount: 1, pressedAt: 100)
                model.rowClicked(testCase.key)
                XCTAssertTrue(spy.commands.isEmpty, "\(name): the first click runs nothing")
                model.pointerDown(surface: testCase.surface, surfaceWasKey: true,
                                  clickCount: 2, pressedAt: 100.2)
                model.rowClicked(testCase.key)
                XCTAssertEqual(spy.commands.map(\.request), [testCase.expected], name)
                XCTAssertEqual(model.list.selection?.key, testCase.key, name)
                XCTAssertEqual(spy.focusListSurfaces, [testCase.surface, testCase.surface], name)
                // A third click does not run it again.
                model.pointerDown(surface: testCase.surface, surfaceWasKey: true,
                                  clickCount: 3, pressedAt: 100.4)
                model.rowClicked(testCase.key)
                XCTAssertEqual(spy.commands.count, 1, name)
            }
        }
    }

    func testDoubleClickWithTheButtonDisabledRunsNothing() {
        let model = makeModel()
        model.surfaceDidShow(.popover)
        spy.indexes[0].finish(succeeded: true)
        spy.searches[0].completion(ok(#"{"conversations":[\#(summaryJSON("x", cwd: nil))]}"#))
        for count in [1, 2] {
            model.pointerDown(surface: .popover, surfaceWasKey: true, clickCount: count)
            model.rowClicked(.conversation(sessionID: "x"))
        }
        XCTAssertTrue(spy.commands.isEmpty)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "x"))
        XCTAssertEqual(spy.focusListSurfaces, [.popover, .popover])
    }

    /// §4.5 "row double-click": ⌘ held at the second press runs Branch
    /// (`resume --fork`, `focus` never) instead of Jump / Resume; with Branch
    /// disabled the double-click runs nothing. The AppKit layer passes ⌘
    /// from the press's modifier flags.
    func testCommandDoubleClickRunsBranch() {
        struct Case {
            let name: String
            let surface: MainSurface
            let key: UnifiedRowKey
            let expected: [DaemonRequest]
        }
        let cases = [
            Case(name: "popover, Running", surface: .popover, key: .running(target: "iterm2:T1"),
                 expected: [.openResumeWindow(cwd: "/Users/example/demo", sessionID: "s1", terminal: "apple-terminal", fork: true)]),
            Case(name: "popover, History", surface: .popover, key: .conversation(sessionID: "a"),
                 expected: [.openResumeWindow(cwd: "/Users/example/demo", sessionID: "a", terminal: "apple-terminal", fork: true)]),
            Case(name: "window, History", surface: .window, key: .conversation(sessionID: "a"),
                 expected: [.openResumeWindow(cwd: "/Users/example/demo", sessionID: "a", terminal: "apple-terminal", fork: true)]),
            Case(name: "popover, Running without a session_id (Branch disabled)", surface: .popover,
                 key: .running(target: "iterm2:T0"), expected: []),
        ]
        for testCase in cases {
            let model = makeModel()
            model.agentsUpdated([agent("iterm2:T1", session: "s1"), agent("iterm2:T0", session: "")])
            if testCase.surface == .popover {
                openPopover(model, delivering: ["a"])
            } else {
                model.windowDidBecomeKey()
                spy.indexes[0].finish(succeeded: true)
                spy.searches[0].completion(ok(resultJSON(["a"])))
            }
            model.pointerDown(surface: testCase.surface, surfaceWasKey: true,
                              clickCount: 1, pressedAt: 100, commandKey: true)
            model.rowClicked(testCase.key)
            XCTAssertTrue(spy.commands.isEmpty, "\(testCase.name): a single ⌘-click runs nothing")
            model.pointerDown(surface: testCase.surface, surfaceWasKey: true,
                              clickCount: 2, pressedAt: 100.2, commandKey: true)
            model.rowClicked(testCase.key)
            XCTAssertEqual(spy.commands.map(\.request), testCase.expected, testCase.name)
            XCTAssertEqual(model.list.selection?.key, testCase.key, testCase.name)
            XCTAssertEqual(model.list.paneSize, .minimized, testCase.name)
        }
    }

    /// §4.5 "key operations": with text in the search field and no
    /// selection, Esc clears the text and leaves the popover open; the next
    /// Esc closes it.
    func testSearchFieldEscapeClearsTheTextBeforeClosing() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.searchFor("needle")
        spy.focusListSurfaces = []
        XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed)
        XCTAssertEqual(model.query, "")
        XCTAssertNil(model.searchedQuery, "the search ends")
        XCTAssertEqual(spy.closePopoverCount, 0, "the text goes first")
        XCTAssertTrue(spy.focusListSurfaces.isEmpty, "focus stays in the search field")
        XCTAssertEqual(key(model, .escape, searchFieldFocused: true), .consumed)
        XCTAssertEqual(spy.closePopoverCount, 1)
    }

    /// Showing the other surface directly (`Open in window` / `Open in
    /// popover`) ends the old surface first: the selection stays, and the
    /// old surface's later close report changes nothing.
    func testSwitchingSurfacesDirectlyKeepsTheSelection() {
        for (from, to) in [(MainSurface.popover, MainSurface.window), (.window, .popover)] {
            let name = "\(from) -> \(to)"
            let model = makeModel()
            model.surfaceDidShow(from)
            spy.indexes.last?.finish(succeeded: true)
            spy.searches.last?.completion(ok(resultJSON(["a"])))
            model.rowClicked(.conversation(sessionID: "a"))
            model.surfaceDidShow(to)
            XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"), "\(name): the selection stays")
            model.surfaceDidHide(from)
            XCTAssertEqual(model.visibleSurface, to, "\(name): the old surface's close is a no-op")
            XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"), name)
        }
    }

    /// `Open in popover` runs in its order: close the window, save the
    /// form, show the popover.
    func testOpenInPopoverClosesTheWindowThenSavesTheFormThenShowsThePopover() {
        let model = makeModel()
        model.openInWindowClicked()
        var steps: [String] = []
        model.onCloseWindowForPopover = {
            steps.append("close window, form \(model.surfaceForm.rawValue)")
        }
        model.onShowPopoverFromWindow = {
            steps.append("show popover, saved \(self.defaults.string(forKey: MainSurfaceDefaultsKeys.surfaceForm) ?? "-")")
        }
        model.openInPopoverClicked()
        XCTAssertEqual(steps, ["close window, form window", "show popover, saved popover"])
    }

    /// Key-status reports and presses from the surface that is not on
    /// screen are ignored; the key status leaves the key hints and the
    /// bottom panel's buttons alone.
    func testKeyStatusAndPressReportsFollowTheVisibleSurface() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        model.surfaceKeyChanged(surface: .window, isKey: false)
        XCTAssertTrue(model.list.isSurfaceKey, "the hidden window's report is ignored")
        model.pointerDown(surface: .window, surfaceWasKey: false)
        XCTAssertNil(model.list.selectionActiveAtPointerDown, "the hidden window's press is ignored")
        model.surfaceKeyChanged(surface: .popover, isKey: false)
        XCTAssertFalse(model.list.isSelectionActive)
        XCTAssertEqual(model.list.footerHints, [.move], "hints follow the search field only")
        XCTAssertNotNil(model.list.listBottomPanel?.buttons, "the buttons follow the search field only")
        // A key event comes from the key window only.
        XCTAssertEqual(key(model, .escape, surface: .popover, searchFieldFocused: false), .consumed)
        XCTAssertTrue(model.list.isSurfaceKey)
        XCTAssertTrue(model.list.isSelectionActive)
    }

    /// The initial focus is the search field whatever the pane shows;
    /// ⌘F moves focus there and leaves the pane open.
    func testInitialFocusIsTheSearchField() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        let search = model.searchFocusRequests[.popover] ?? 0
        model.requestInitialFocus()
        XCTAssertEqual(model.searchFocusRequests[.popover], search + 1)
        XCTAssertNil(model.searchFocusRequests[.window], "a popover request never reaches the window")
        model.showPane(.conversation(sessionID: "a"))
        XCTAssertNil(model.paneFocusRequests[.popover], "opening the pane leaves the focus where it is")
        model.requestInitialFocus()
        XCTAssertEqual(model.searchFocusRequests[.popover], search + 2)
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "f"), [.command]), .consumed)
        XCTAssertEqual(model.list.paneSize, .normal)
        XCTAssertEqual(model.searchFocusRequests[.popover], search + 3)
    }

    // MARK: - Stars, pin, message line

    func testStarClicksAreShownAtOnceAndSentToTheDaemon() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b", "c"])
        model.starClicked(sessionID: "c")
        model.starClicked(sessionID: "a")
        XCTAssertEqual(spy.marks.map(\.request), [
            .mark(.star(sessionID: "c", position: .bottom)),
            .mark(.star(sessionID: "a", position: .bottom)),
        ])
        XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["c", "a"])
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["b"])
        XCTAssertNil(model.list.selection)
        // Accepted: nothing else is asked.
        spy.marks[0].reply(#"{"ok":true}"#)
        XCTAssertEqual(spy.marks.count, 2)
    }

    /// §4.6 "stars": a Running row's star sends `star` / `unstar` like a
    /// History row's; a conversation not in the index sends nothing; a
    /// refusal puts the daemon's lists back the same way.
    func testRunningRowStarClicks() {
        let model = makeModel()
        openPopover(model, delivering: ["s1", "h1"])
        model.agentsUpdated([agent("iterm2:T1", session: "s1"), agent("iterm2:T2", session: "new")])
        model.starClicked(sessionID: "new")
        XCTAssertTrue(spy.marks.isEmpty, "not in the index: nothing is sent")
        model.starClicked(sessionID: "s1")
        XCTAssertEqual(spy.marks.map(\.request), [.mark(.star(sessionID: "s1", position: .bottom))])
        XCTAssertEqual(model.list.runningRows.map(\.sessionID), ["s1", "new"], "the row stays in Running")
        XCTAssertEqual(model.list.runningRows.first?.symbol.tooltip, "Unstar")
        spy.marks[0].completion(.failure(.errorResponse("not_found")))
        XCTAssertEqual(spy.marks.last?.request, .marks)
        spy.marks.last?.reply(#"{"ok":true,"starred":[],"archived":[]}"#)
        XCTAssertEqual(model.list.stars, [])
        XCTAssertEqual(model.list.runningRows.first?.symbol.tooltip, "Star")
    }

    /// §4.6 "stars": a status change of a Running entry missing from the
    /// search result re-runs the search with the current query.
    func testAStatusChangeOfAnUnindexedEntryRerunsTheSearch() {
        let model = makeModel()
        openPopover(model, delivering: ["s1"])
        model.agentsUpdated([agent("iterm2:T1", session: "s1")])
        XCTAssertEqual(spy.searches.count, 1, "an entry in the result: no search")
        model.agentsUpdated([agent("iterm2:T1", session: "s1"), agent("iterm2:T2", session: "new")])
        XCTAssertEqual(spy.searches.count, 2)
        XCTAssertEqual(spy.searches[1].request, .conversationsSearch(query: ""))
    }

    func testARefusedChangePutsTheDaemonsListsBack() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b", "c"])
        model.starClicked(sessionID: "b")
        XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["b"])
        spy.marks[0].completion(.failure(.errorResponse("archived")))
        XCTAssertEqual(spy.marks.last?.request, .marks)
        spy.marks.last?.reply(#"{"ok":true,"starred":[],"archived":["b"]}"#)
        XCTAssertEqual(model.list.starredRows.map(\.sessionID), [])
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a", "c"])
        XCTAssertEqual(model.list.archived, ["b"])
    }

    func testTheDaemonsListsReplaceTheShownOnes() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b", "c"])
        model.marksDelivered(MarkLists(starred: ["c", "a"], archived: ["b"]))
        XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["c", "a"])
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), [])
        model.marksDelivered(MarkLists(starred: ["a"], archived: []))
        XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["a"])
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["b", "c"])
    }

    func testCollapsedSectionsPersistToTheInjectedDefaults() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.starClicked(sessionID: "a")
        model.pointerDown(surface: .popover, surfaceWasKey: true, clickCount: 1)
        model.headingClicked(.recent)
        model.pointerDown(surface: .popover, surfaceWasKey: true, clickCount: 1)
        model.headingClicked(.history)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.collapsedSections) as? [String],
                       ["history", "recent"])
        XCTAssertEqual(model.list.headings.map(\.isOpen), [false])
        // The popover and the window share the model; a new model (a
        // relaunch) reads the closed headings back.
        let reloaded = makeModel()
        XCTAssertEqual(reloaded.list.collapsedSections, [.history, .recent])
        reloaded.headingClicked(.history)
        reloaded.headingClicked(.recent)
        XCTAssertEqual(reloaded.list.collapsedSections, [])
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.collapsedSections) as? [String], [],
                       "reopening is remembered too")
    }

    // MARK: - Sections and the row drag (§4.5 "collapsing sections" / "row drag")

    func testAHeadingClickOnANonKeyWindowMakesItKeyAndToggles() {
        let model = makeModel()
        var madeKey: [MainSurface] = []
        model.onMakeSurfaceKey = { madeKey.append($0) }
        model.surfaceDidShow(.window)
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
        model.surfaceKeyChanged(surface: .window, isKey: false)
        model.pointerDown(surface: .window, surfaceWasKey: false, clickCount: 1)
        model.headingClicked(.history)
        XCTAssertEqual(madeKey, [.window], "the same click makes the window key")
        XCTAssertEqual(model.list.collapsedSections, [.history], "and toggles the section")
        XCTAssertTrue(spy.focusListSurfaces.isEmpty, "the keyboard focus stays where it was")
    }

    /// A press on a row of the popover that moves 4pt.
    private func dragRow(_ model: MainSurfaceModel, _ key: UnifiedRowKey, clickCount: Int = 1) {
        model.pointerDown(surface: .popover, surfaceWasKey: true, clickCount: clickCount)
        model.rowPressed(key, clickCount: clickCount, onStar: false, x: 50, y: 50)
        model.rowPressDragged(x: 50, y: 46)
    }

    func testEscDuringARowDragCancelsTheDragAndKeepsThePopoverOpen() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        model.starClicked(sessionID: "a")
        dragRow(model, .conversation(sessionID: "a"))
        XCTAssertNotNil(model.list.cardDrag)
        XCTAssertEqual(key(model, .downArrow), .consumed, "other keys do nothing during a drag")
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "a"))
        XCTAssertEqual(key(model, .escape), .consumed)
        XCTAssertNil(model.list.cardDrag)
        XCTAssertEqual(spy.closePopoverCount, 0, "Esc cancels the drag only")
        XCTAssertEqual(key(model, .escape), .consumed)
        XCTAssertNil(model.list.selection, "after the drag Esc deselects")
        XCTAssertEqual(spy.closePopoverCount, 0)
        XCTAssertEqual(key(model, .escape), .consumed)
        XCTAssertEqual(spy.closePopoverCount, 1, "with no selection Esc closes the popover")
    }

    func testADropSendsTheOrderAndASearchCancelsADrag() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b", "c"])
        model.starClicked(sessionID: "a")
        model.starClicked(sessionID: "b")
        dragRow(model, .conversation(sessionID: "c"))
        model.cardDragMoved(.element(.row(.conversation(sessionID: "a")), upperHalf: true))
        model.cardDragEnded()
        XCTAssertEqual(spy.marks.last?.request, .mark(.star(sessionID: "c", position: .before("a"))))
        XCTAssertEqual(model.list.starredRows.map(\.sessionID), ["c", "a", "b"])

        dragRow(model, .conversation(sessionID: "b"))
        XCTAssertNotNil(model.list.cardDrag)
        model.searchFor("  ")
        XCTAssertNotNil(model.list.cardDrag, "a blank query starts no search")
        model.query = "x"
        XCTAssertNotNil(model.list.cardDrag, "typing starts no search")
        model.submitSearch()
        XCTAssertNil(model.list.cardDrag, "a search starting cancels the drag")
        XCTAssertTrue(model.list.isSearching, "searching from Enter, before any result")
        model.query = ""
        XCTAssertTrue(model.list.isSearching, "deleting the text keeps the search")
        model.submitSearch()
        XCTAssertFalse(model.list.isSearching, "Enter on the empty field ends it, before the browse result")
    }

    func testTheReasonARowCannotBeDraggedGoesAwayAfterTheScheduledTime() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        let before = spy.scheduled.count
        dragRow(model, .conversation(sessionID: "a"))
        XCTAssertNil(model.list.cardDrag)
        XCTAssertEqual(model.list.dragRefusal?.text, "Click the star to add it to Starred")
        XCTAssertEqual(spy.scheduled.count, before + 1)
        XCTAssertEqual(spy.scheduled.last?.seconds, 2, "§9")
        spy.scheduled.last?.action()
        XCTAssertNil(model.list.dragRefusal)
    }

    func testKeepOnTopPersistsAndNotifies() {
        let model = makeModel()
        XCTAssertFalse(model.keepOnTop, "default OFF")
        model.keepOnTopClicked()
        XCTAssertTrue(model.keepOnTop)
        XCTAssertEqual(defaults.object(forKey: MainSurfaceDefaultsKeys.windowKeepOnTop) as? Bool, true)
        XCTAssertEqual(spy.keepOnTopChanges, [true])
        XCTAssertTrue(makeModel().keepOnTop)
    }

    func testFullScreenStateIsTheWindowsOnly() {
        let model = makeModel()
        XCTAssertFalse(model.windowFullScreen, "default: not full screen")
        XCTAssertEqual(model.windowFullScreenTopInset, 0)
        model.windowTopInsetChanged(28)
        XCTAssertEqual(model.topInset(for: .window), 0, "no inset outside full screen")

        model.windowFullScreenChanged(true)
        model.windowTopInsetChanged(28)
        XCTAssertTrue(model.isFullScreen(.window))
        XCTAssertFalse(model.isFullScreen(.popover), "the popover is never full screen")
        XCTAssertEqual(model.topInset(for: .window), 28)
        XCTAssertEqual(model.topInset(for: .popover), 0)
        model.windowTopInsetChanged(-4)
        XCTAssertEqual(model.topInset(for: .window), 0, "never negative")

        model.windowTopInsetChanged(28)
        model.windowFullScreenChanged(false)
        XCTAssertFalse(model.isFullScreen(.window))
        XCTAssertEqual(model.topInset(for: .window), 0, "leaving full screen drops the inset")
    }

    /// A window closed while in full screen reports no exit: the state
    /// resets with the close.
    func testClosingTheWindowResetsTheFullScreenState() {
        let model = makeModel()
        model.surfaceDidShow(.window)
        model.windowFullScreenChanged(true)
        model.windowTopInsetChanged(28)
        model.surfaceDidHide(.window)
        XCTAssertFalse(model.windowFullScreen)
        XCTAssertEqual(model.windowFullScreenTopInset, 0)
    }

    func testWarningsAreStoredForTheFooter() {
        let model = makeModel()
        model.setWarnings([.disconnected, .automationPermission])
        XCTAssertEqual(model.warnings.map(\.text), [
            "Disconnected from daemon \u{2014} reconnecting\u{2026}",
            "Automation permission needed (run \"shiibar-cc doctor\")",
        ])
    }

    // MARK: - Text size (§4.5 "text size")

    private func storedTextSize() -> Any? {
        defaults.object(forKey: TextSizeStore.defaultsKey)
    }

    func testTextSizeKeysSaveTheValueAndSendItToThePane() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        XCTAssertEqual(model.webPane.textSizePoints, 13, "the pane starts at the stored value")
        let cmd: ListKeyModifiers = [.command]
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "="), cmd), .consumed)
        XCTAssertEqual(model.textSize.size.points, 14)
        XCTAssertEqual(storedTextSize() as? Int, 14, "saved as a whole number")
        XCTAssertEqual(model.webPane.textSizePoints, 14)
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "+"), [.command, .shift]), .consumed)
        XCTAssertEqual(model.textSize.size.points, 15)
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "-"), cmd, surface: .popover, searchFieldFocused: true), .consumed,
                       "the keys work while the search field has focus")
        XCTAssertEqual(model.textSize.size.points, 14)
        XCTAssertEqual(model.webPane.textSizePoints, 14)
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "0"), cmd), .consumed)
        XCTAssertEqual(model.textSize.size.points, 13)
        XCTAssertEqual(storedTextSize() as? Int, 13)
        XCTAssertEqual(model.webPane.textSizePoints, 13)
    }

    func testTextSizeKeysAtTheEndsChangeNothingButAreConsumed() {
        let cmd: ListKeyModifiers = [.command]
        let cases: [(String, Double, String, Int)] = [
            ("⌘= at 18 (stored 20 reads as 18)", 20, "=", 18),
            ("⌘− at 9", 9, "-", 9),
            ("⌘0 at 13", 13, "0", 13),
        ]
        for (name, stored, character, points) in cases {
            defaults = InMemoryDefaults()
            defaults.startWithTheListOnly()
            defaults.set(stored, forKey: TextSizeStore.defaultsKey)
            let model = makeModel()
            openPopover(model, delivering: ["a"])
            XCTAssertEqual(model.webPane.textSizePoints, Double(points), name)
            var emissions = 0
            let subscription = model.textSize.$size.dropFirst().sink { _ in emissions += 1 }
            XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: character), cmd), .consumed, name)
            subscription.cancel()
            XCTAssertEqual(model.textSize.size.points, points, name)
            XCTAssertEqual(emissions, 0, "\(name): nothing is published, so nothing reaches the pane")
            XCTAssertEqual(model.webPane.textSizePoints, Double(points), name)
            XCTAssertEqual(storedTextSize() as? Double, stored, "\(name): the stored entry is not rewritten")
        }
    }

    /// §9: the layout follows the icons only, so a text size change never
    /// changes it, and the selection is kept across a switch.
    func testTextSizeChangeKeepsTheLayout() {
        let model = makeModel()
        model.layoutClicked(.right)
        model.windowDidBecomeKey()
        XCTAssertEqual(model.list.layout, .right)
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
        model.rowClicked(.conversation(sessionID: "b"))

        for _ in 0..<5 { model.textSize.increase() }
        XCTAssertEqual(model.list.layout, .right, "18: still the right layout")
        for _ in 0..<9 { model.textSize.decrease() }
        XCTAssertEqual(model.list.layout, .right, "9: still the right layout")
        model.textSize.reset()

        model.showTheWindowListOnly()
        XCTAssertEqual(model.list.layout, .bottom)
        XCTAssertEqual(model.list.paneSize, .minimized)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "b"), "the selection is kept")
        model.layoutClicked(.right)
        XCTAssertEqual(model.list.layout, .right)
        XCTAssertEqual(model.list.selection?.key, .conversation(sessionID: "b"))
    }

    // MARK: - Settings > Terminal (§4.5 "Settings window" > Terminal, §4.6 "Resume and Branch")

    /// The installed apps the Terminal setting's lookup sees, by bundle id,
    /// and how many lookups ran (no real app is looked up).
    private final class InstalledApps {
        var apps: [String: InstalledTerminalApp] = [:]
        var lookups = 0
    }

    private func attachTerminalSetting(
        _ model: MainSurfaceModel, stored: ResumeTerminal, installed: InstalledApps, center: NotificationCenter
    ) -> ResumeTerminalSetting {
        ResumeTerminal.save(stored, to: defaults)
        let setting = ResumeTerminalSetting(defaults: defaults, lookup: { id in
            installed.lookups += 1
            return installed.apps[id]
        }, center: center)
        setting.attach(to: model)
        return setting
    }

    /// Resume and Branch pass the Settings value as `--terminal`; the
    /// terminals of the sessions in the agent list play no part, and a new
    /// pick applies to the next click.
    func testResumeAndBranchPassTheTerminalSettingWhateverTheAgentListShows() {
        let model = makeModel()
        let installed = InstalledApps()
        installed.apps["com.mitchellh.ghostty"] = InstalledTerminalApp(shortVersion: "1.4.0")
        let setting = attachTerminalSetting(model, stored: .ghostty, installed: installed, center: NotificationCenter())
        model.agentsUpdated([
            agent("apple-terminal:/dev/ttys001", session: "s1"),
            agent("iterm2:w0t0p0:U2", session: "s2"),
            agent("process:4242", session: "s3"),
        ])
        openPopover(model, delivering: ["a"])
        guard let history = panelButtons(model, selecting: .conversation(sessionID: "a")) else { return }
        model.buttonClicked(history.primary)
        XCTAssertEqual(spy.commands.last?.request,
                       .openResumeWindow(cwd: "/Users/example/demo", sessionID: "a", terminal: "ghostty", fork: false))
        guard let undrivable = panelButtons(model, selecting: .running(target: "process:4242")) else { return }
        model.buttonClicked(undrivable.branch)
        XCTAssertEqual(spy.commands.last?.request,
                       .openResumeWindow(cwd: "/Users/example/demo", sessionID: "s3", terminal: "ghostty", fork: true))

        setting.select(.appleTerminal)
        guard let running = panelButtons(model, selecting: .running(target: "iterm2:w0t0p0:U2")) else { return }
        model.buttonClicked(running.branch)
        XCTAssertEqual(spy.commands.last?.request,
                       .openResumeWindow(cwd: "/Users/example/demo", sessionID: "s2", terminal: "apple-terminal", fork: true))
    }

    /// While the chosen terminal cannot be used, Resume and Branch are
    /// disabled with the reason (also over a missing cwd's disabled Resume),
    /// and neither a click, Enter nor ⌘Enter runs them. Jump stays.
    func testUnusableTerminalDisablesResumeAndBranchWithTheReason() {
        let model = makeModel()
        let installed = InstalledApps()
        let setting = attachTerminalSetting(model, stored: .iterm2, installed: installed, center: NotificationCenter())
        let tooltip = "iTerm2 is not installed \u{2014} choose a terminal in Settings"
        model.agentsUpdated([agent("iterm2:w0t0p0:U1", session: "s1")])
        model.surfaceDidShow(.popover)
        spy.indexes.last?.finish(succeeded: true)
        spy.searches[0].completion(ok(
            #"{"conversations":[\#(summaryJSON("a")),\#(summaryJSON("b", cwd: nil))]}"#))

        guard let history = panelButtons(model, selecting: .conversation(sessionID: "a")) else { return }
        XCTAssertEqual(history.primary, RowButton(kind: .resume, invocation: nil, tooltip: tooltip))
        XCTAssertEqual(history.branch, RowButton(kind: .branch, invocation: nil, tooltip: tooltip))
        model.buttonClicked(history.primary)
        model.buttonClicked(history.branch)
        _ = key(model, .returnKey)
        _ = key(model, .returnKey, .command)
        XCTAssertEqual(spy.commands.count, 0, "nothing runs while the terminal cannot be used")

        guard let noCwd = panelButtons(model, selecting: .conversation(sessionID: "b")) else { return }
        XCTAssertEqual(noCwd.primary.tooltip, tooltip, "the terminal's reason wins over the missing cwd")
        XCTAssertEqual(noCwd.branch.tooltip, tooltip)

        guard let running = panelButtons(model, selecting: .running(target: "iterm2:w0t0p0:U1")) else { return }
        XCTAssertEqual(running.primary.invocation, .jump(target: "iterm2:w0t0p0:U1"), "Jump is not affected")
        XCTAssertFalse(running.branch.isEnabled)

        // Installed meanwhile: the next show decides again and enables them.
        installed.apps["com.googlecode.iterm2"] = InstalledTerminalApp(shortVersion: "3.7.6")
        model.surfaceDidHide(.popover)
        model.surfaceDidShow(.popover)
        guard let enabled = panelButtons(model, selecting: .conversation(sessionID: "b")) else { return }
        XCTAssertEqual(enabled.primary, RowButton(kind: .resume, invocation: nil, tooltip: "Resume"),
                       "back to the missing cwd's disabled Resume")
        guard let again = panelButtons(model, selecting: .conversation(sessionID: "a")) else { return }
        XCTAssertTrue(again.primary.isEnabled)
        XCTAssertTrue(again.branch.isEnabled)
        XCTAssertEqual(setting.availability, .available)
    }

    /// Availability is decided again when a surface shows (after the
    /// show's own work) and when the app becomes active (§4.5).
    func testAvailabilityIsDecidedAgainOnSurfaceShowAndAppActivation() {
        let model = makeModel()
        let installed = InstalledApps()
        let center = NotificationCenter()
        let setting = attachTerminalSetting(model, stored: .ghostty, installed: installed, center: center)
        XCTAssertEqual(setting.availability, .notInstalled(.ghostty))
        XCTAssertEqual(model.list.resumeTerminalAvailability, .notInstalled(.ghostty))

        installed.apps["com.mitchellh.ghostty"] = InstalledTerminalApp(shortVersion: "1.3.1")
        let before = installed.lookups
        model.surfaceDidShow(.popover)
        XCTAssertEqual(spy.surfaceShownCount, 1, "the show's existing work still runs")
        XCTAssertGreaterThan(installed.lookups, before)
        XCTAssertEqual(setting.availability, .ghosttyTooOld)
        XCTAssertEqual(model.list.resumeTerminalAvailability, .ghosttyTooOld)

        installed.apps["com.mitchellh.ghostty"] = InstalledTerminalApp(shortVersion: "1.4.0")
        center.post(name: NSApplication.didBecomeActiveNotification, object: nil)
        XCTAssertEqual(setting.availability, .available)
        XCTAssertEqual(model.list.resumeTerminalAvailability, .available)
    }
}
