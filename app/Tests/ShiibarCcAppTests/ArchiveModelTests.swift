import AppKit
import ShiibarCcCore
import XCTest
@testable import ShiibarCcApp

/// Archive through the shared model (DESIGN.md §4.6 "Archive" / "Archive
/// view" / "conversation pane", §4.5 "⌄ menu"): the more button's menu
/// (never shown — a spy stands for it), the changes sent to the daemon, the
/// Archive view's search field and scroll requests, and the pane's `No
/// conversation to show`. Every outward action is a spy; defaults are in
/// memory.
@MainActor
final class ArchiveModelTests: XCTestCase {
    @MainActor
    private final class Spy {
        let requester = StubDaemonRequester()
        var searches: [StubDaemonRequester.Sent] { requester.searches }
        var shows: [StubDaemonRequester.Sent] { requester.shows }
        /// The index on open.
        var indexes: [StubDaemonRequester.Stream] { requester.openIndexes }
        /// The conversation pane's own index runs.
        var paneIndexes: [StubDaemonRequester.Stream] { requester.paneIndexes }
        var rowMenus: [(items: [RowMenuItem], completion: @MainActor (RowMenuCommand?) -> Void)] = []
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
        let model = MainSurfaceModel(
            home: "/Users/example",
            defaults: defaults,
            textSize: TextSizeStore(defaults: defaults),
            requester: spy.requester,
            schedule: { _, _ in },
            markReadSchedule: { _, _ in }
        )
        model.onPresentRowMenu = { items, _, _, completion in spy.rowMenus.append((items, completion)) }
        return model
    }

    private func resultJSON(_ ids: [String], live: Set<String> = []) -> String {
        let items = ids.map {
            #"{"session_id":"\#($0)","cwd":"/Users/example/demo","title":"t","updated_at":1,"live":\#(live.contains($0)),"last_prompt":null}"#
        }
        return #"{"conversations":[\#(items.joined(separator: ","))]}"#
    }


    private func openPopover(_ model: MainSurfaceModel, delivering ids: [String]) {
        model.surfaceDidShow(.popover)
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.reply(resultJSON(ids))
    }

    private func key(_ id: String) -> UnifiedRowKey { .conversation(sessionID: id) }

    /// The changes sent to the daemon, in order.
    private func sentMarks() -> [DaemonRequest] {
        spy.requester.sent.map(\.request).filter { if case .mark = $0 { return true } else { return false } }
    }

    // MARK: - The more button's menu

    func testTheMoreButtonOpensTheMenuAndArchiveIsSavedWithoutANewSearch() {
        let model = makeModel()
        openPopover(model, delivering: ["a", "b"])
        let searches = spy.searches.count
        model.moreButtonClicked(key("a"), anchor: NSView())
        XCTAssertEqual(spy.rowMenus.map(\.items), [[RowMenuItem(command: .archive, title: "Archive", isEnabled: true)]])
        XCTAssertEqual(model.openRowMenuKey, key("a"), "the box shows its open-menu ground")
        XCTAssertNil(model.list.selection, "the click selects nothing")
        spy.rowMenus[0].completion(.archive)
        XCTAssertNil(model.openRowMenuKey)
        XCTAssertEqual(sentMarks(), [.mark(.archive(sessionID: "a"))])
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["b"])
        XCTAssertEqual(spy.searches.count, searches, "shown at once, without a new search")
    }

    func testClosingTheMenuWithoutAChoiceChangesNothing() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.moreButtonClicked(key("a"), anchor: NSView())
        spy.rowMenus[0].completion(nil)
        XCTAssertNil(model.openRowMenuKey)
        XCTAssertEqual(sentMarks(), [])
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a"])
    }

    func testALiveRowsMenuHasADisabledArchive() {
        let model = makeModel()
        model.surfaceDidShow(.popover)
        spy.indexes.last?.finish(succeeded: true)
        spy.searches.last?.reply(resultJSON(["a"], live: ["a"]))
        model.moreButtonClicked(key("a"), anchor: NSView())
        XCTAssertEqual(spy.rowMenus.first?.items, [RowMenuItem(command: .archive, title: "Archive", isEnabled: false)])
    }

    func testWithoutAnAnchorNoMenuOpens() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.moreButtonClicked(key("a"), anchor: nil)
        XCTAssertTrue(spy.rowMenus.isEmpty)
        XCTAssertNil(model.openRowMenuKey)
    }

    // MARK: - The Archive view through the model

    func testTheArchiveViewKeepsTheQueryAndSwitchesThePlaceholder() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["b"]))
        openPopover(model, delivering: ["a", "b"])
        model.query = "x"
        XCTAssertEqual(model.list.searchPlaceholder, "Search (2+ characters)")
        model.archivedMenuItemChosen()
        XCTAssertTrue(model.list.isArchiveView)
        XCTAssertEqual(model.query, "x", "switching keeps the search text")
        XCTAssertEqual(model.list.searchPlaceholder, "Search archived")
        XCTAssertEqual(model.list.archivedRows.map(\.sessionID), ["b"])
        model.archiveHeadingClicked()
        XCTAssertFalse(model.list.isArchiveView)
        XCTAssertEqual(model.query, "x")
    }

    func testUnarchiveFromTheArchiveViewMenu() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["b", "a"]))
        openPopover(model, delivering: ["a", "b", "c"])
        model.archivedMenuItemChosen()
        model.moreButtonClicked(key("a"), anchor: NSView())
        XCTAssertEqual(spy.rowMenus.first?.items, [RowMenuItem(command: .unarchive, title: "Unarchive", isEnabled: true)])
        spy.rowMenus[0].completion(.unarchive)
        XCTAssertEqual(sentMarks(), [.mark(.unarchive(sessionID: "a"))])
        XCTAssertEqual(model.list.archivedRows.map(\.sessionID), ["b"])
    }

    /// §4.2: the daemon keeps the archived list; the app stores nothing,
    /// and a relaunched model shows the list the daemon sends.
    func testTheArchivedListComesFromTheDaemonAfterARelaunch() {
        let first = makeModel()
        openPopover(first, delivering: ["a", "b"])
        first.moreButtonClicked(key("a"), anchor: NSView())
        spy.rowMenus[0].completion(.archive)
        let relaunched = makeModel()
        openPopover(relaunched, delivering: ["a", "b"])
        XCTAssertEqual(relaunched.list.archived.sessionIDs, [])
        relaunched.marksDelivered(MarkLists(archived: ["a"]))
        XCTAssertEqual(relaunched.list.recentRows.map(\.sessionID), ["b"])
    }

    /// §4.6 "Archive view": not remembered — closing the popover, and a
    /// switch to the window, show the normal list next time.
    func testClosingTheSurfaceReturnsToTheNormalList() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["a"]))
        openPopover(model, delivering: ["a", "b"])
        model.archivedMenuItemChosen()
        model.surfaceDidHide(.popover)
        XCTAssertFalse(model.list.isArchiveView)
        model.surfaceDidShow(.popover)
        model.archivedMenuItemChosen()
        model.surfaceDidShow(.window)
        XCTAssertFalse(model.list.isArchiveView, "the form switch closes the popover first")
    }

    /// §4.6 "Archive view": shown from its top; back on the normal list, its
    /// scroll position returns. Until the list has scrolled for the switch,
    /// no scroll position is recorded over the one just set.
    func testScrollRequestsAroundTheArchiveView() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["a"]))
        openPopover(model, delivering: ["a", "b", "c"])
        let normal = ListScrollAnchor(key: key("c"), offset: 12)
        model.listScrollAnchor = normal
        model.archivedMenuItemChosen()
        XCTAssertEqual(model.scrollToTopRequest, 1)
        XCTAssertNil(model.listScrollAnchor)
        XCTAssertTrue(model.isListScrollRestorePending)
        model.listScrollRestoreDone()
        model.listScrollAnchor = ListScrollAnchor(key: key("a"), offset: 3)
        model.archivedMenuItemChosen()
        XCTAssertEqual(model.scrollRestoreRequest, 1)
        XCTAssertEqual(model.scrollToTopRequest, 1)
        XCTAssertEqual(model.listScrollAnchor, normal)
        XCTAssertTrue(model.isListScrollRestorePending)
        model.listScrollRestoreDone()
        XCTAssertFalse(model.isListScrollRestorePending)
    }

    /// Back from the Archive view when the normal list never recorded a
    /// position, or its row left the normal list: the top, not the Archive
    /// view's offset.
    func testReturningWithoutAUsableAnchorScrollsToTheTop() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["a"]))
        openPopover(model, delivering: ["a", "b", "c"])
        model.archivedMenuItemChosen()
        model.listScrollAnchor = ListScrollAnchor(key: key("a"), offset: 3)
        model.archivedMenuItemChosen()
        XCTAssertEqual(model.scrollToTopRequest, 2, "never scrolled: the top")
        XCTAssertEqual(model.scrollRestoreRequest, 0)
        XCTAssertNil(model.listScrollAnchor)

        model.listScrollAnchor = ListScrollAnchor(key: key("c"), offset: 5)
        model.archivedMenuItemChosen()
        // While the Archive view is shown, a new browse result no longer
        // holds the anchor's conversation.
        model.refresh()
        spy.searches.last?.reply(resultJSON(["a", "b"]))
        model.archivedMenuItemChosen()
        XCTAssertFalse(model.list.isArchiveView)
        XCTAssertEqual(model.scrollToTopRequest, 4, "its row left the normal list: the top")
        XCTAssertEqual(model.scrollRestoreRequest, 0)
        XCTAssertNil(model.listScrollAnchor)
    }

    // MARK: - The search field's placeholder

    func testSearchFieldPlaceholder() {
        XCTAssertEqual(ConversationsSearchField.placeholder, "Search (2+ characters)")
        let view = SearchFieldView()
        XCTAssertEqual(view.textField.placeholderString, "Search (2+ characters)")
        view.placeholder = "Search archived"
        XCTAssertEqual(view.textField.placeholderString, "Search archived")
        XCTAssertEqual(view.placeholder, "Search archived")
    }

    // MARK: - The row menu as built (never shown)

    func testRowMenuAsBuilt() {
        let handler = RowMenuHandler()
        let menu = handler.menu(for: [.archive(isEnabled: false)])
        XCTAssertFalse(menu.autoenablesItems, "the flag keeps the value of the moment the menu opened")
        XCTAssertEqual(menu.items.map(\.title), ["Archive"])
        XCTAssertFalse(menu.items[0].isEnabled)
        XCTAssertTrue(menu.items[0].target === handler)
        XCTAssertEqual(menu.items[0].keyEquivalent, "")
        XCTAssertNil(handler.chosen)
        let unarchive = handler.menu(for: [.unarchive])
        XCTAssertEqual(unarchive.items.map(\.title), ["Unarchive"])
        XCTAssertTrue(unarchive.items[0].isEnabled)
        handler.choose(unarchive.items[0])
        XCTAssertEqual(handler.chosen, .unarchive)
    }

    /// The menu's right edge is the button's right edge; its top is 4pt
    /// below the button (screen coordinates, y up).
    func testRowMenuPlacement() {
        let origin = RowMenuPlacement.origin(anchorScreenRect: NSRect(x: 300, y: 500, width: 20, height: 20),
                                             menuWidth: 120)
        XCTAssertEqual(origin, NSPoint(x: 200, y: 496))
    }

    // MARK: - The pane's `No conversation to show` (§4.6)

    private func agent(_ target: String, session: String) -> Agent {
        Agent(target: target, status: .idle, unreviewed: false, sessionId: session,
              cwd: "/Users/example/demo", task: nil, message: nil, createdAt: 1, since: 0, lastSeen: 0)
    }

    func testARunningRowsShowNotInIndexShowsNoConversationAndReruns() {
        let model = makeModel()
        model.agentsUpdated([agent("iterm2:T1", session: "s1")])
        openPopover(model, delivering: ["a"])
        model.rowClicked(.running(target: "iterm2:T1"))
        model.paneBandClicked()
        // A Running row's conversation: index first, then show (§4.6).
        XCTAssertTrue(spy.shows.isEmpty)
        XCTAssertEqual(spy.paneIndexes.count, 1)
        spy.paneIndexes[0].finish(succeeded: true)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "s1")])
        spy.shows[0].reply(StubReply.notInIndex)
        XCTAssertTrue(model.paneShowsNoConversation)
        XCTAssertNil(model.paneLoadError, "not the one-line error")
        XCTAssertEqual(ConversationPaneModel.noMessagesText, "No conversation to show")

        // Refresh runs show again, once its search has landed (the search
        // catches the index up; show reads it as it is). The line stays
        // while reloading and after a reload that fails.
        let searches = spy.searches.count
        model.refresh()
        XCTAssertEqual(spy.searches.count, searches + 1)
        XCTAssertEqual(spy.shows.count, 1, "not before the search result")
        spy.searches.last?.reply(resultJSON(["a", "s1"]))
        XCTAssertEqual(spy.shows.count, 2, "after the search result")
        XCTAssertEqual(spy.shows[1].request, .conversationsShow(sessionID: "s1"))
        XCTAssertTrue(model.paneShowsNoConversation, "kept while reloading")
        spy.shows[1].reply(StubReply.notInIndex)
        XCTAssertTrue(model.paneShowsNoConversation)
        XCTAssertNil(model.paneLoadError)

        // Choosing the row again runs index and show again.
        model.minimizeBottomPane()
        model.paneBandClicked()
        XCTAssertEqual(spy.paneIndexes.count, 2)
        spy.paneIndexes[1].finish(succeeded: true)
        XCTAssertEqual(spy.shows.count, 3)
        spy.shows[2].reply(StubReply.show(#"{"session_id":"s1","cwd":"/Users/example/demo","title":"t","messages":[]}"#))
        XCTAssertFalse(model.paneShowsNoConversation)
        XCTAssertNil(model.paneLoadError)
    }

    /// The Running row ends and its selection moves to the History row with
    /// the same session_id: the pane loads it again instead of keeping
    /// `No conversation to show`.
    func testNoConversationDoesNotSurviveTheMoveToTheHistoryRow() {
        let model = makeModel()
        model.agentsUpdated([agent("iterm2:T1", session: "s1")])
        openPopover(model, delivering: ["a"])
        model.rowClicked(.running(target: "iterm2:T1"))
        model.paneBandClicked()
        spy.paneIndexes.last?.finish(succeeded: true)
        spy.shows[0].reply(StubReply.notInIndex)
        XCTAssertTrue(model.paneShowsNoConversation)
        model.agentsUpdated([])
        XCTAssertEqual(spy.shows.count, 1, "awaiting the refetch: still the Running row")
        spy.searches.last?.reply(resultJSON(["s1", "a"]))
        XCTAssertEqual(model.list.selection?.key, key("s1"))
        XCTAssertEqual(spy.shows.count, 2)
        XCTAssertEqual(spy.shows[1].request, .conversationsShow(sessionID: "s1"))
        XCTAssertFalse(model.paneShowsNoConversation)
    }

    func testAHistoryRowsShowNotInIndexKeepsTheErrorLine() {
        let model = makeModel()
        openPopover(model, delivering: ["a"])
        model.rowClicked(key("a"))
        model.paneBandClicked()
        spy.shows[0].reply(StubReply.notInIndex)
        XCTAssertEqual(model.paneLoadError, MainSurfaceModel.unavailableText)
        XCTAssertFalse(model.paneShowsNoConversation)
        // Refresh reloads a History row's conversation too (§4.6 trigger 3);
        // a reload that fails keeps the error line.
        model.refresh()
        XCTAssertEqual(spy.shows.count, 1, "not before the search result")
        spy.searches.last?.reply(resultJSON(["a"]))
        XCTAssertEqual(spy.shows.count, 2)
        XCTAssertEqual(model.paneLoadError, MainSurfaceModel.unavailableText, "kept while reloading")
        spy.shows[1].reply(StubReply.notInIndex)
        XCTAssertEqual(model.paneLoadError, MainSurfaceModel.unavailableText)
        XCTAssertFalse(model.paneShowsNoConversation)
    }

    func testAnArchiveViewRowsShowNotInIndexKeepsTheErrorLine() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["a"]))
        openPopover(model, delivering: ["a"])
        model.archivedMenuItemChosen()
        model.rowClicked(key("a"))
        model.paneBandClicked()
        spy.shows[0].reply(StubReply.notInIndex)
        XCTAssertEqual(model.paneLoadError, MainSurfaceModel.unavailableText)
        XCTAssertFalse(model.paneShowsNoConversation)
    }
}
