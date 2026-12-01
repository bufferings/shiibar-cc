import XCTest

@testable import ShiibarCcCore

/// The star on Running rows (DESIGN.md §4.5 "the list has three sections",
/// §4.6 "stars"): left of the status symbol, shown and clicked like a
/// History row's star; a conversation that is not in the index yet, or an
/// entry with no session_id, shows a faint star whose click sends nothing.
final class RunningRowStarTests: XCTestCase {
    // MARK: - Which star

    func testTheStarOfARunningRow() {
        struct Case {
            let name: String
            let sessionID: String
            let stars: StarredList
            let isIndexed: Bool
            let expected: RunningRowStar
        }
        let cases = [
            Case(name: "starred", sessionID: "s", stars: ["s"], isIndexed: true, expected: .starred),
            Case(name: "starred, not in the result", sessionID: "s", stars: ["s"], isIndexed: false,
                 expected: .starred),
            Case(name: "in the index", sessionID: "s", stars: ["x"], isIndexed: true, expected: .starrable),
            Case(name: "not in the index", sessionID: "s", stars: [], isIndexed: false, expected: .unavailable),
            Case(name: "no session_id", sessionID: "", stars: [], isIndexed: true, expected: .unavailable),
        ]
        for c in cases {
            XCTAssertEqual(RunningRowStar.of(sessionID: c.sessionID, stars: c.stars, isIndexed: c.isIndexed),
                           c.expected, c.name)
        }
    }

    func testTooltips() {
        let cases: [(RunningRowStar, String)] = [
            (.starred, "Unstar"),
            (.starrable, "Star"),
            (.unavailable, "Available after the first message"),
        ]
        for (star, tooltip) in cases {
            XCTAssertEqual(star.tooltip, tooltip, "\(star)")
            XCTAssertEqual(RowColumnSymbol.status(.idle, unreviewed: false, star: star).tooltip, tooltip, "\(star)")
        }
    }

    func testTheStarIsLeftOfTheStatusSymbol() {
        for star in [RunningRowStar.starred, .starrable, .unavailable] {
            XCTAssertEqual(RowColumnSymbol.status(.waiting, unreviewed: true, star: star).boxes, [.star, .status])
        }
    }

    /// A conversation counts as in the index when the latest search result
    /// has its session_id (a browse result lists the whole index).
    func testRunningRowsTakeTheStarFromTheResultAndTheStars() {
        let agents = [
            UL.agent("t1", session: "indexed", createdAt: 40),
            UL.agent("t2", session: "starred", createdAt: 30),
            UL.agent("t3", session: "new", createdAt: 20),
            UL.agent("t4", session: "", createdAt: 10),
        ]
        let rows = UnifiedListBuilder.runningRows(
            agents: agents, results: [UL.summary("indexed"), UL.summary("starred"), UL.summary("other")],
            isFiltered: false, stars: ["starred"], now: UL.now, home: UL.home)
        XCTAssertEqual(rows.map(\.symbol), [
            .status(.idle, unreviewed: false, star: .starrable),
            .status(.idle, unreviewed: false, star: .starred),
            .status(.idle, unreviewed: false, star: .unavailable),
            .status(.idle, unreviewed: false, star: .unavailable),
        ])
        let beforeAnyResult = UnifiedListBuilder.runningRows(
            agents: agents, results: nil, isFiltered: false, stars: [], now: UL.now, home: UL.home)
        XCTAssertEqual(beforeAnyResult.map(\.symbol.tooltip), Array(repeating: RunningRowStar.unavailableTooltip, count: 4))
    }

    // MARK: - Clicks in the list state

    private func runningState(stars: StarredList = []) -> UnifiedListState {
        var state = UnifiedListState(home: UL.home, now: UL.now, stars: stars)
        state.handle(.historyDelivered([UL.summary("s1"), UL.summary("h1")], isFiltered: false))
        state.handle(.agentsUpdated([
            UL.agent("t1", session: "s1", createdAt: 30),
            UL.agent("t2", session: "new", createdAt: 20),
            UL.agent("t3", session: "", createdAt: 10),
        ]))
        return state
    }

    private func star(_ state: UnifiedListState, _ target: String) -> RunningRowStar? {
        guard case .status(_, _, let star)? = state.runningRows.first(where: { $0.id == .running(target: target) })?.symbol
        else { return nil }
        return star
    }

    func testStarringARunningRowSendsStarAtTheBottomAndKeepsTheRowInRunning() {
        var state = runningState(stars: ["h1"])
        XCTAssertEqual(star(state, "t1"), .starrable)
        XCTAssertEqual(state.handle(.starToggled(sessionID: "s1")),
                       [.sendMark(.star(sessionID: "s1", position: .bottom))])
        XCTAssertEqual(state.stars, ["h1", "s1"], "added at the end")
        XCTAssertEqual(star(state, "t1"), .starred)
        XCTAssertEqual(state.runningRows.map(\.sessionID), ["s1", "new", ""], "the row stays in Running")
        XCTAssertEqual(state.starredRows.map(\.sessionID), ["h1"], "not shown in Starred while running")
        XCTAssertNil(state.selection, "a star click never selects")

        XCTAssertEqual(state.handle(.starToggled(sessionID: "s1")), [.sendMark(.unstar(sessionID: "s1"))])
        XCTAssertEqual(state.stars, ["h1"])
        XCTAssertEqual(star(state, "t1"), .starrable)
        XCTAssertEqual(state.runningRows.map(\.sessionID), ["s1", "new", ""])
    }

    func testAStarredRunningRowEndsAtTheEndOfStarred() {
        var state = runningState(stars: ["h1"])
        state.handle(.starToggled(sessionID: "s1"))
        state.handle(.agentsUpdated([]))
        XCTAssertEqual(state.starredRows.map(\.sessionID), ["h1", "s1"])
    }

    func testAClickOnAStarThatCannotBeUsedSendsNothing() {
        var state = runningState()
        XCTAssertEqual(star(state, "t2"), .unavailable, "not in the index yet")
        XCTAssertEqual(star(state, "t3"), .unavailable, "no session_id")
        XCTAssertEqual(state.handle(.starToggled(sessionID: "new")), [])
        XCTAssertEqual(state.handle(.starToggled(sessionID: "")), [])
        XCTAssertEqual(state.stars, [])
        XCTAssertEqual(star(state, "t2"), .unavailable)
        XCTAssertNil(state.selection)
    }

    func testTheStarBecomesUsableOnceTheConversationIsInTheResult() {
        var state = runningState()
        state.handle(.historyDelivered([UL.summary("new"), UL.summary("s1"), UL.summary("h1")], isFiltered: false))
        XCTAssertEqual(star(state, "t2"), .starrable)
        XCTAssertEqual(state.handle(.starToggled(sessionID: "new")),
                       [.sendMark(.star(sessionID: "new", position: .bottom))])
    }

    func testTheDaemonsStarsShowOnTheRunningRow() {
        var state = runningState()
        state.handle(.marksDelivered(starred: ["s1"], archived: []))
        XCTAssertEqual(star(state, "t1"), .starred)
        state.handle(.marksDelivered(starred: [], archived: []))
        XCTAssertEqual(star(state, "t1"), .starrable)
    }

    /// §4.5 "row drag": a press on the star starts no drag and shows no
    /// reason; elsewhere on a Running row the reason is shown.
    func testAPressOnARunningRowsStarShowsNoDragReason() {
        let state = runningState()
        XCTAssertNil(state.dragRefusal(key: .running(target: "t1"), onStar: true))
        XCTAssertEqual(state.dragRefusal(key: .running(target: "t1"), onStar: false), .running)
        XCTAssertFalse(state.canStartCardDrag(key: .running(target: "t1"), clickCount: 1, onStar: true))
    }

    // MARK: - Refetch for entries not in the result

    private func refetches(_ effects: [UnifiedListEffect]) -> Int {
        effects.filter { $0 == .refetchHistory }.count
    }

    private func browsed(_ ids: [String]) -> UnifiedListState {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        state.handle(.historyDelivered(ids.map { UL.summary($0) }, isFiltered: false))
        return state
    }

    func testAStatusChangeOfAnEntryNotInTheResultRefetches() {
        struct Case {
            let name: String
            let agent: Agent
            let expected: Int
        }
        let cases = [
            Case(name: "not in the result", agent: UL.agent("t", session: "new"), expected: 1),
            Case(name: "in the result", agent: UL.agent("t", session: "s1"), expected: 0),
            Case(name: "no session_id", agent: UL.agent("t", session: ""), expected: 0),
            Case(name: "unknown status", agent: UL.agent("t", status: .unknown, session: "new"), expected: 0),
        ]
        for c in cases {
            var state = browsed(["s1"])
            XCTAssertEqual(refetches(state.handle(.agentsUpdated([c.agent]))), c.expected, c.name)
        }
    }

    func testNoRefetchBeforeTheFirstResultOrWithoutAChange() {
        var state = UnifiedListState(home: UL.home, now: UL.now)
        XCTAssertEqual(refetches(state.handle(.agentsUpdated([UL.agent("t", session: "new")]))), 0,
                       "the first result is already on its way")
        state.handle(.historyDelivered([UL.summary("s1")], isFiltered: false))
        XCTAssertEqual(
            refetches(state.handle(.agentsUpdated([UL.agent("t", session: "new"), UL.agent("u", session: "s1")]))),
            0, "the unindexed entry did not change; only an indexed one was added")
        XCTAssertEqual(
            refetches(state.handle(.agentsUpdated([UL.agent("t", status: .working, session: "new"), UL.agent("u", session: "s1")]))),
            1, "the unindexed entry changed")
    }

    func testABurstIsCoalescedToOneInFlightAndOneFollowUp() {
        var state = browsed(["s1"])
        XCTAssertEqual(refetches(state.handle(.agentsUpdated([UL.agent("t", session: "new")]))), 1)
        XCTAssertEqual(state.unindexedRefetch, .inFlight)
        XCTAssertEqual(refetches(state.handle(.agentsUpdated([UL.agent("t", status: .working, session: "new")]))), 0)
        XCTAssertEqual(refetches(state.handle(.agentsUpdated([UL.agent("t", status: .waiting, session: "new")]))), 0)
        XCTAssertEqual(state.unindexedRefetch, .followUpPending)
        XCTAssertEqual(refetches(state.handle(.historyDelivered([UL.summary("s1")], isFiltered: false))), 1,
                       "one follow-up while the entry is still not in the result")
        XCTAssertEqual(state.unindexedRefetch, .inFlight)
        XCTAssertEqual(refetches(state.handle(.historyDelivered([UL.summary("s1")], isFiltered: false))), 0)
        XCTAssertEqual(state.unindexedRefetch, .idle)
    }

    func testTheFollowUpIsSkippedOnceTheEntryIsInTheResult() {
        var state = browsed(["s1"])
        state.handle(.agentsUpdated([UL.agent("t", session: "new")]))
        state.handle(.agentsUpdated([UL.agent("t", status: .working, session: "new")]))
        XCTAssertEqual(refetches(state.handle(.historyDelivered([UL.summary("new"), UL.summary("s1")], isFiltered: false))), 0)
        XCTAssertEqual(state.unindexedRefetch, .idle)
        guard case .status(_, _, let star)? = state.runningRows.first?.symbol else { return XCTFail("a Running row") }
        XCTAssertEqual(star, .starrable)
    }

    func testAFailedSearchEndsTheRefetchInFlight() {
        var state = browsed(["s1"])
        state.handle(.agentsUpdated([UL.agent("t", session: "new")]))
        XCTAssertEqual(refetches(state.handle(.historyFetchFailed)), 0)
        XCTAssertEqual(state.unindexedRefetch, .idle)
        XCTAssertEqual(refetches(state.handle(.agentsUpdated([UL.agent("t", status: .working, session: "new")]))), 1,
                       "the next status change refetches again")
    }

    func testARemovedRowsRefetchAlsoAnswersTheTrigger() {
        var state = browsed(["s1"])
        state.handle(.agentsUpdated([UL.agent("gone", session: "s1")]))
        let effects = state.handle(.agentsUpdated([UL.agent("t", session: "new")]))
        XCTAssertEqual(refetches(effects), 1, "one search for both triggers")
        XCTAssertEqual(state.unindexedRefetch, .inFlight)
    }
}
