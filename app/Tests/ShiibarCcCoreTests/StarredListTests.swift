import XCTest

@testable import ShiibarCcCore

/// The stars as an ordered list (DESIGN.md §4.6 "stars", §8.60): a new star
/// goes to the end, removing keeps the others' order, and the daemon's
/// lists replace the shown ones (§4.2).
final class StarredListTests: XCTestCase {
    /// Search order (newest first): n0, n1, n2, n3.
    private let results = (0..<4).map { UL.summary("n\($0)", updatedAt: Int64(9_000 - $0)) }

    // MARK: - Order rules

    func testANewStarGoesToTheEnd() {
        let list: StarredList = ["n3", "n1"]
        XCTAssertEqual(list.toggled("n0").sessionIDs, ["n3", "n1", "n0"])
    }

    func testRemovingAStarKeepsTheOthersInOrder() {
        let list: StarredList = ["n3", "n0", "n1"]
        XCTAssertEqual(list.toggled("n0").sessionIDs, ["n3", "n1"])
        XCTAssertEqual(list.removing("n3")?.sessionIDs, ["n0", "n1"])
        XCTAssertNil(list.removing("n2"), "not starred: nothing to remove")
    }

    func testARepeatedSessionIDCountsOnceAtItsFirstPlace() {
        XCTAssertEqual(StarredList(["b", "a", "b", "c", "a"]).sessionIDs, ["b", "a", "c"])
    }

    private let shownABCD = ["a", "b", "c", "d"]

    func testMovingPlacesTheRowBeforeTheTarget() {
        let list: StarredList = ["a", "b", "c", "d"]
        XCTAssertEqual(list.moving("d", before: "b", shown: shownABCD)?.sessionIDs, ["a", "d", "b", "c"])
        XCTAssertEqual(list.moving("a", before: nil, shown: shownABCD)?.sessionIDs, ["b", "c", "d", "a"])
        XCTAssertEqual(list.moving("a", before: "d", shown: shownABCD)?.sessionIDs, ["b", "c", "a", "d"])
        XCTAssertEqual(list.moving("new", before: "c", shown: shownABCD)?.sessionIDs, ["a", "b", "new", "c", "d"],
                       "a Recent row is starred at the place")
        XCTAssertEqual(list.moving("new", before: nil, shown: shownABCD)?.sessionIDs, ["a", "b", "c", "d", "new"])
    }

    func testAMoveThatKeepsTheOrderChangesNothing() {
        let list: StarredList = ["a", "b", "c"]
        XCTAssertNil(list.moving("b", before: "b", shown: shownABCD), "onto itself")
        XCTAssertNil(list.moving("b", before: "c", shown: shownABCD), "right before its own next")
        XCTAssertNil(list.moving("c", before: nil, shown: shownABCD), "the last row to the end")
        XCTAssertNil(list.moving("a", before: "zzz", shown: shownABCD), "an unknown target")
    }

    /// A hidden (running) star between shown rows: a drop that leaves the
    /// displayed order as it is changes nothing, so the hidden one keeps its
    /// place.
    func testADropAtTheSameDisplayedPlaceWithAHiddenStarChangesNothing() {
        let list: StarredList = ["a", "b", "s1", "c"]
        let shown = ["a", "b", "c"]
        XCTAssertNil(list.moving("b", before: "c", shown: shown), "b on its own lower half")
        XCTAssertNil(list.moving("c", before: nil, shown: shown), "c to the end")
        XCTAssertEqual(list.moving("c", before: "b", shown: shown)?.sessionIDs, ["a", "c", "b", "s1"])
        let last: StarredList = ["a", "L", "s1"]
        XCTAssertNil(last.moving("L", before: nil, shown: ["a", "L"]), "L on its own lower half")
        XCTAssertEqual(last.moving("a", before: nil, shown: ["a", "L"])?.sessionIDs, ["L", "s1", "a"])
    }

    // MARK: - In the list state

    func testAStarClickShowsTheChangeAndSendsIt() {
        var state = UnifiedListState(home: UL.home, now: UL.now, stars: ["n3"])
        state.handle(.historyDelivered(results, isFiltered: false))
        XCTAssertEqual(state.handle(.starToggled(sessionID: "n0")),
                       [.sendMark(.star(sessionID: "n0", position: .bottom))])
        XCTAssertEqual(state.starredRows.map(\.sessionID), ["n3", "n0"])
        XCTAssertEqual(state.handle(.starToggled(sessionID: "n3")), [.sendMark(.unstar(sessionID: "n3"))])
        XCTAssertEqual(state.starredRows.map(\.sessionID), ["n0"])
    }

    func testTheDaemonsListsReplaceTheShownOnes() {
        var state = UnifiedListState(home: UL.home, now: UL.now, stars: ["n3"])
        state.handle(.historyDelivered(results, isFiltered: false))
        XCTAssertEqual(state.handle(.marksDelivered(starred: ["n1", "gone", "n0"], archived: ["n2"])), [])
        XCTAssertEqual(state.starredRows.map(\.sessionID), ["n1", "n0"])
        XCTAssertEqual(state.recentRows.map(\.sessionID), ["n3"], "n2 is archived")
        XCTAssertEqual(state.archived, ["n2"])
    }

    func testABrowseResultNeverChangesTheLists() {
        // §4.6: dropping the marks of conversations that left the index is
        // the daemon's.
        var state = UnifiedListState(home: UL.home, now: UL.now, stars: ["n1", "gone", "n0"], archived: ["gone2"])
        XCTAssertEqual(state.handle(.historyDelivered(results, isFiltered: false)), [])
        XCTAssertEqual(state.stars, ["n1", "gone", "n0"])
        XCTAssertEqual(state.archived, ["gone2"])
    }
}
