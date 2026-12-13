import ShiibarCcCore
import XCTest
@testable import ShiibarCcApp

/// Lowering the unreviewed flag through the shared model (DESIGN.md §4.5
/// "operations that lower the unreviewed flag", "notification click",
/// §8.66, §9): the mark-read timer is the injected scheduler (fired by the
/// test, never by the clock), and `seen` and every other daemon request go
/// to a stub requester that the test answers.
@MainActor
final class SelectionMarkReadModelTests: XCTestCase {
    @MainActor
    private final class Spy {
        let requester = StubDaemonRequester()
        var commands: [StubDaemonRequester.Sent] { requester.commands }
        /// The mark-read timer's scheduled answers.
        var markReadTimers: [(seconds: Double, action: @MainActor () -> Void)] = []
        var focusListSurfaces: [MainSurface] = []
    }

    private var spy = Spy()
    private var defaults = InMemoryDefaults()
    private let undrivable = "process:4242"
    private let jumpable = "iterm2:A"

    override func setUp() {
        super.setUp()
        defaults = InMemoryDefaults()
        defaults.startWithTheListOnly()
    }

    private func makeModel() -> MainSurfaceModel {
        spy = Spy()
        let spy = self.spy
        let model = MainSurfaceModel(
            home: "/Users/example",
            defaults: defaults,
            textSize: TextSizeStore(defaults: defaults),
            requester: spy.requester,
            schedule: { _, _ in },
            markReadSchedule: { seconds, action in spy.markReadTimers.append((seconds: seconds, action: action)) }
        )
        model.onFocusList = { spy.focusListSurfaces.append($0) }
        return model
    }

    private func agent(_ target: String, session: String, unreviewed: Bool, createdAt: Int64) -> Agent {
        Agent(target: target, status: .idle, unreviewed: unreviewed, sessionId: session,
              cwd: "/Users/example/demo", task: nil, message: nil, createdAt: createdAt, since: 0, lastSeen: 0)
    }

    private func agents(unreviewed: Bool = true) -> [Agent] {
        [agent(jumpable, session: "sa", unreviewed: unreviewed, createdAt: 20),
         agent(undrivable, session: "sp", unreviewed: unreviewed, createdAt: 10)]
    }

    private func resultJSON(_ ids: [String]) -> String {
        let items = ids.map {
            #"{"session_id":"\#($0)","cwd":"/Users/example/demo","title":"t","updated_at":1,"live":false,"last_prompt":null}"#
        }
        return #"{"conversations":[\#(items.joined(separator: ","))]}"#
    }

    private func open(_ model: MainSurfaceModel, agents: [Agent]) {
        model.agentsUpdated(agents)
        model.surfaceDidShow(.popover)
        spy.requester.openIndexes.last?.finish(succeeded: true)
        spy.requester.searches.last?.reply(resultJSON(["h1"]))
    }

    private var seenCommands: [DaemonRequest] {
        spy.commands.map(\.request).filter { if case .seen = $0 { return true } else { return false } }
    }

    private func key(_ model: MainSurfaceModel, _ key: ListKey, _ modifiers: ListKeyModifiers = [],
                     searchFieldFocused: Bool = false) -> MainSurfaceModel.KeyRouting {
        model.handleKey(key: key, modifiers: modifiers, surface: .popover, hasMarkedText: false,
                        searchFieldFocused: searchFieldFocused)
    }

    // MARK: - The timer

    /// Selecting runs nothing; the timer is scheduled for §9's time, and its
    /// answer runs `seen` once for the unreviewed row.
    func testSelectingSchedulesTheTimerAndItsAnswerRunsSeenOnce() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: undrivable))
        XCTAssertTrue(seenCommands.isEmpty, "selecting does not mark read")
        XCTAssertEqual(spy.markReadTimers.map(\.seconds), [1], "§9: one second")
        spy.markReadTimers[0].action()
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])
        spy.markReadTimers[0].action()
        XCTAssertEqual(seenCommands.count, 1, "a spent timer runs nothing again")
    }

    func testKeySelectionsScheduleTheTimer() {
        // ↑ / ↓.
        let arrows = makeModel()
        open(arrows, agents: agents())
        XCTAssertEqual(key(arrows, .downArrow), .consumed)
        XCTAssertEqual(key(arrows, .downArrow), .consumed)
        XCTAssertEqual(spy.markReadTimers.count, 2)
        spy.markReadTimers[0].action()
        XCTAssertTrue(seenCommands.isEmpty, "the row ↓ passed over stays unreviewed")
        spy.markReadTimers[1].action()
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])

        // Enter with list focus and no selection.
        let enter = makeModel()
        open(enter, agents: agents())
        XCTAssertEqual(key(enter, .returnKey), .consumed)
        XCTAssertEqual(enter.list.selection?.key, .running(target: jumpable))
        XCTAssertEqual(spy.markReadTimers.count, 1)
        spy.markReadTimers[0].action()
        XCTAssertEqual(seenCommands, [.seen(target: jumpable)])

        // Enter in the search field selects nothing, so no timer starts.
        let field = makeModel()
        open(field, agents: agents())
        XCTAssertEqual(key(field, .returnKey, searchFieldFocused: true), .consumed)
        XCTAssertNil(field.list.selection)
        XCTAssertTrue(spy.markReadTimers.isEmpty)
    }

    /// Closing the surface cancels; reopening carries no elapsed time over.
    func testClosingCancelsAndReopeningStartsNothing() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: undrivable))
        model.surfaceDidHide(.popover)
        spy.markReadTimers[0].action()
        XCTAssertTrue(seenCommands.isEmpty)
        model.surfaceDidShow(.popover)
        XCTAssertEqual(spy.markReadTimers.count, 1, "a kept selection starts nothing")
        XCTAssertEqual(model.list.selection?.key, .running(target: undrivable))
    }

    func testTheSurfaceStoppingBeingKeyKeepsTheTimer() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: undrivable))
        model.surfaceKeyChanged(surface: .popover, isKey: false)
        spy.markReadTimers[0].action()
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])
    }

    /// §4.5: keys that scroll the conversation pane and focus changes
    /// never mark read.
    func testConversationPaneKeysDoNotMarkRead() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: jumpable))
        spy.markReadTimers[0].action()
        model.paneBandClicked()
        XCTAssertEqual(model.list.paneSize, .normal)
        model.agentsUpdated(agents())
        let before = spy.markReadTimers.count
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: " ")), .passToConversationPane)
        XCTAssertEqual(key(model, .other(charactersIgnoringModifiers: "\u{F72D}")), .passToConversationPane)
        model.searchFieldFocusChanged(surface: .popover, focused: false)
        XCTAssertEqual(spy.markReadTimers.count, before)
        XCTAssertEqual(seenCommands.count, 1, "only the first selection's seen")
    }

    /// §4.5: Enter on a row that cannot be jumped to starts the timer over,
    /// with the bottom pane open too.
    func testEnterOnARowThatCannotJumpStartsOver() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: undrivable))
        model.paneBandClicked()
        XCTAssertEqual(key(model, .returnKey), .consumed)
        XCTAssertEqual(spy.markReadTimers.count, 2)
        spy.markReadTimers[0].action()
        XCTAssertTrue(seenCommands.isEmpty, "the replaced timer runs nothing")
        spy.markReadTimers[1].action()
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])
    }

    // MARK: - rekey

    func testRekeyDuringTheTimerMarksTheNewTarget() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: undrivable))
        let renamed = "ghostty:/dev/ttys004"
        model.targetRekeyed(from: undrivable, to: renamed)
        model.agentsUpdated([agents()[0], agent(renamed, session: "sp", unreviewed: true, createdAt: 10)])
        XCTAssertEqual(model.list.selection?.key, .running(target: renamed), "the selection carries over")
        XCTAssertEqual(spy.markReadTimers.count, 1, "the carried selection starts nothing new")
        spy.markReadTimers[0].action()
        XCTAssertEqual(seenCommands, [.seen(target: renamed)])
    }

    /// §4.5: a `rekey` between the start and the end of `seen` sends it once
    /// more to the new target when that entry is unreviewed; not after the
    /// end, and not to an entry that is not unreviewed.
    func testSeenIsResentOnceForARekeyWhileItRuns() {
        let renamed = "ghostty:/dev/ttys004"
        let model = makeModel()
        open(model, agents: agents())
        model.markRead(target: undrivable)
        model.targetRekeyed(from: undrivable, to: renamed)
        model.agentsUpdated([agents()[0], agent(renamed, session: "sp", unreviewed: true, createdAt: 10)])
        spy.commands[0].reply(StubReply.ack)
        XCTAssertEqual(seenCommands, [.seen(target: undrivable), .seen(target: renamed)])
        spy.commands[1].reply(StubReply.ack)
        XCTAssertEqual(seenCommands.count, 2, "once only")

        // The rekey after the end.
        let after = makeModel()
        open(after, agents: agents())
        after.markRead(target: undrivable)
        spy.commands[0].reply(StubReply.ack)
        after.targetRekeyed(from: undrivable, to: renamed)
        after.agentsUpdated([agents()[0], agent(renamed, session: "sp", unreviewed: true, createdAt: 10)])
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])

        // The new entry is not unreviewed when the seen ends.
        let reviewed = makeModel()
        open(reviewed, agents: agents())
        reviewed.markRead(target: undrivable)
        reviewed.targetRekeyed(from: undrivable, to: renamed)
        reviewed.agentsUpdated([agents()[0], agent(renamed, session: "sp", unreviewed: false, createdAt: 10)])
        spy.commands[0].reply(StubReply.ack)
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])
    }

    // MARK: - Notification click

    func testNotificationClickSelectsTheRowClearsTheSearchAndStartsOver() {
        let model = makeModel()
        open(model, agents: agents())
        model.rowClicked(.running(target: undrivable))
        model.searchFor("needle")
        XCTAssertTrue(model.list.isSearching)
        spy.focusListSurfaces = []
        model.notificationClicked(target: undrivable)
        XCTAssertEqual(model.query, "", "the search text is cleared")
        XCTAssertNil(model.searchedQuery, "the search ends")
        XCTAssertFalse(model.list.isSearching)
        XCTAssertEqual(model.list.selection?.key, .running(target: undrivable), "a selected row stays selected")
        XCTAssertEqual(spy.focusListSurfaces, [.popover])
        XCTAssertEqual(spy.markReadTimers.count, 2, "started over")
        spy.markReadTimers[0].action()
        XCTAssertTrue(seenCommands.isEmpty)
        spy.markReadTimers[1].action()
        XCTAssertEqual(seenCommands, [.seen(target: undrivable)])
    }

    func testNotificationClickForAGoneEntryOnlyOpens() {
        let model = makeModel()
        open(model, agents: agents())
        model.searchFor("needle")
        model.notificationClicked(target: "process:999")
        XCTAssertEqual(model.query, "needle")
        XCTAssertEqual(model.searchedQuery, "needle")
        XCTAssertNil(model.list.selection)
        XCTAssertTrue(spy.markReadTimers.isEmpty)
    }
}
