import ShiibarCcCore
import XCTest
@testable import ShiibarCcApp

/// The conversation pane reload through the shared model (DESIGN.md §4.6
/// "conversation pane" / "conversation pane reload", §8.65, §9): the three
/// triggers, the procedures (index then show; search then show), the
/// follow-up reload, the collapsing of triggers, and how a result is
/// applied. Every daemon request goes to a stub the test answers; the
/// scheduler and the clock are injected; defaults are in memory.
@MainActor
final class ConversationPaneReloadModelTests: XCTestCase {
    @MainActor
    private final class Spy {
        let requester = StubDaemonRequester()
        var searches: [StubDaemonRequester.Sent] { requester.searches }
        var shows: [StubDaemonRequester.Sent] { requester.shows }
        /// The index on open / on key.
        var openIndexes: [StubDaemonRequester.Stream] { requester.openIndexes }
        /// The conversation pane's own index runs.
        var paneIndexes: [StubDaemonRequester.Stream] { requester.paneIndexes }
        var scheduled: [(seconds: Double, action: @MainActor () -> Void)] = []
    }

    private var spy = Spy()
    private var defaults = InMemoryDefaults()
    private let now: Int64 = 10_000
    private let target = "iterm2:T1"

    override func setUp() {
        super.setUp()
        defaults = InMemoryDefaults()
        defaults.startWithTheListOnly()
    }

    private func makeModel() -> MainSurfaceModel {
        spy = Spy()
        let spy = self.spy
        let fixedNow = TimeInterval(now)
        return MainSurfaceModel(
            home: "/Users/example",
            defaults: defaults,
            textSize: TextSizeStore(defaults: defaults),
            requester: spy.requester,
            clock: { Date(timeIntervalSince1970: fixedNow) },
            schedule: { seconds, action in spy.scheduled.append((seconds: seconds, action: action)) },
            markReadSchedule: { _, _ in }
        )
    }

    // MARK: - Fixtures

    private func ok(_ line: String) -> DaemonReply { .reply(line) }
    /// A `conversations_show` answer holding the conversation.
    private func showOK(_ detailJSON: String) -> DaemonReply { .reply(StubReply.show(detailJSON)) }
    /// A `conversations_show` answer for a session id not in the index.
    private let notInIndex = DaemonReply.reply(StubReply.notInIndex)
    /// No answer (no daemon).
    private let failed = DaemonReply.failure(.connect("no daemon"))

    private func resultJSON(_ ids: [String], updatedAt: Int64 = 1) -> String {
        let items = ids.map {
            #"{"session_id":"\#($0)","cwd":"/Users/example/demo","title":"t","updated_at":\#(updatedAt),"live":false,"last_prompt":null}"#
        }
        return #"{"conversations":[\#(items.joined(separator: ","))]}"#
    }

    /// A `conversations_show` conversation; messages alternate user / assistant from
    /// seq 0. `updatedAt` nil omits the field.
    private func showJSON(_ id: String, texts: [String], updatedAt: Int64? = 9_000) -> String {
        let messages = texts.enumerated().map { index, text in
            #"{"seq":\#(index),"role":"\#(index % 2 == 0 ? "user" : "assistant")","text":"\#(text)"}"#
        }
        let updated = updatedAt.map { #""updated_at":\#($0),"# } ?? ""
        return #"{"session_id":"\#(id)","cwd":"/Users/example/demo","title":"t",\#(updated)"messages":[\#(messages.joined(separator: ","))]}"#
    }

    private func agent(_ status: AgentStatus, session: String = "s1", unreviewed: Bool = false,
                       task: String? = nil) -> Agent {
        Agent(target: target, status: status, unreviewed: unreviewed, sessionId: session,
              cwd: "/Users/example/demo", task: task, message: nil, createdAt: 1, since: 0, lastSeen: 0)
    }

    /// The window in the right layout with `agents` running and `ids` as History
    /// (the open index and its search completed).
    private func openWindow(_ model: MainSurfaceModel, agents: [Agent] = [], delivering ids: [String] = ["a"]) {
        model.agentsUpdated(agents)
        model.layoutClicked(.right)
        model.windowDidBecomeKey()
        XCTAssertEqual(model.visibleSurface, .window)
        spy.openIndexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(ids)))
    }

    /// The Running row selected and its first load (index, show) done. Its
    /// conversation has messages, so it is in the search result too (a
    /// Running entry missing from the result triggers a refetch — DESIGN.md
    /// §4.6 "stars").
    private func showRunningRow(_ model: MainSurfaceModel, texts: [String] = ["hello", "hi"]) {
        openWindow(model, agents: [agent(.idle)], delivering: ["a", "s1"])
        model.rowClicked(.running(target: target))
        spy.paneIndexes.last?.finish(succeeded: true)
        spy.shows.last?.completion(showOK(showJSON("s1", texts: texts)))
        XCTAssertEqual(model.lastPaneRender, .load)
    }

    private var scheduledFollowUps: Int {
        spy.scheduled.filter { $0.seconds == ConversationPaneReload.followUpSeconds }.count
    }

    // MARK: - Trigger 1: index, then show

    func testAStatusChangeRunsIndexThenShowAndNoSearch() {
        let model = makeModel()
        showRunningRow(model)
        let searches = spy.searches.count
        model.agentsUpdated([agent(.working)])
        XCTAssertEqual(spy.paneIndexes.count, 2)
        XCTAssertEqual(spy.paneIndexes[1].request, .conversationsIndex)
        XCTAssertEqual(spy.shows.count, 1, "show waits for the index")
        spy.paneIndexes[1].finish(succeeded: false)
        XCTAssertEqual(spy.shows.count, 2, "show runs however the index ended")
        XCTAssertEqual(spy.shows[1].request, .conversationsShow(sessionID: "s1"))
        XCTAssertEqual(spy.searches.count, searches, "no search")
    }

    func testOnlyAStatusChangeIsATrigger() {
        let model = makeModel()
        showRunningRow(model)
        model.agentsUpdated([agent(.idle, unreviewed: true)])
        model.agentsUpdated([agent(.idle, unreviewed: true, task: "another task")])
        XCTAssertEqual(spy.paneIndexes.count, 1, "unreviewed and other fields alone are no trigger")
    }

    func testThePaneIndexAndTheOpenIndexNeverCancelEachOther() {
        let model = makeModel()
        model.agentsUpdated([agent(.idle)])
        model.layoutClicked(.right)
        model.windowDidBecomeKey()
        // The open index is still running when the Running row is selected.
        model.rowClicked(.running(target: target))
        XCTAssertEqual(spy.paneIndexes.count, 1)
        XCTAssertFalse(spy.openIndexes[0].handle.isCancelled, "the pane's index leaves the open index alone")
        spy.paneIndexes[0].finish(succeeded: true)
        spy.shows.last?.completion(showOK(showJSON("s1", texts: ["hello"])))

        model.agentsUpdated([agent(.working)])
        XCTAssertEqual(spy.paneIndexes.count, 2)
        XCTAssertFalse(spy.openIndexes[0].handle.isCancelled)
        model.windowDidBecomeKey()
        XCTAssertEqual(spy.openIndexes.count, 2)
        XCTAssertFalse(spy.paneIndexes[1].handle.isCancelled, "the open index leaves the pane's index alone")
    }

    func testThePaneIndexOutputChangesNoListState() {
        let model = makeModel()
        showRunningRow(model)
        XCTAssertNil(model.messageText)
        model.agentsUpdated([agent(.working)])
        let run = spy.paneIndexes[1]
        run.onLine(#"{"event":"start","total":120,"full_build":true}"#)
        run.onLine(#"{"event":"progress","done":60,"total":120}"#)
        run.onLine(#"{"event":"error","message":"boom"}"#)
        XCTAssertNil(model.messageText, "no Indexing N of M")
        XCTAssertFalse(model.list.isFullBuild, "the search field stays enabled")
        run.finish(succeeded: false)
        XCTAssertNil(model.messageText, "no Indexing failed")
        XCTAssertNil(model.messageError)
        XCTAssertFalse(model.list.isFullBuild)
        XCTAssertEqual(model.list.recentRows.map(\.sessionID), ["a"], "History stays")
    }

    func testAStatusChangeWhileNoSurfaceIsShownRunsNothing() {
        let model = makeModel()
        showRunningRow(model)
        model.surfaceDidHide(.window)
        model.agentsUpdated([agent(.working)])
        XCTAssertEqual(spy.paneIndexes.count, 1)
        XCTAssertEqual(spy.shows.count, 1)
    }

    // MARK: - The follow-up reload after trigger 1

    /// Run trigger 1 to completion and return the index of its follow-up
    /// in `spy.scheduled`.
    private func completeStatusChangeReload(_ model: MainSurfaceModel, to status: AgentStatus = .working) -> Int {
        let follow = scheduledFollowUps
        model.agentsUpdated([agent(status)])
        spy.paneIndexes.last?.finish(succeeded: true)
        spy.shows.last?.completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(scheduledFollowUps, follow + 1, "the follow-up is scheduled after the reload completed")
        return spy.scheduled.lastIndex { $0.seconds == ConversationPaneReload.followUpSeconds } ?? -1
    }

    func testTheFollowUpRunsOnceAfterTheDelay() {
        let model = makeModel()
        showRunningRow(model)
        let followUp = completeStatusChangeReload(model)
        XCTAssertEqual(spy.scheduled[followUp].seconds, 2)
        let indexes = spy.paneIndexes.count
        spy.scheduled[followUp].action()
        XCTAssertEqual(spy.paneIndexes.count, indexes + 1, "the follow-up: index")
        spy.paneIndexes.last?.finish(succeeded: true)
        XCTAssertEqual(spy.shows.last?.request, .conversationsShow(sessionID: "s1"))
        let follow = scheduledFollowUps
        spy.shows.last?.completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(scheduledFollowUps, follow, "no further follow-up after the follow-up")
    }

    func testTheFollowUpDoesNotRunAfterAnotherReloadStarted() {
        let model = makeModel()
        showRunningRow(model)
        let followUp = completeStatusChangeReload(model)
        model.refresh()
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        spy.shows.last?.completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        let indexes = spy.paneIndexes.count
        let shows = spy.shows.count
        spy.scheduled[followUp].action()
        XCTAssertEqual(spy.paneIndexes.count, indexes)
        XCTAssertEqual(spy.shows.count, shows)
    }

    func testTheFollowUpDoesNotRunAfterTheConversationChanged() {
        let model = makeModel()
        showRunningRow(model)
        let followUp = completeStatusChangeReload(model)
        model.rowClicked(.conversation(sessionID: "a"))
        let indexes = spy.paneIndexes.count
        let shows = spy.shows.count
        spy.scheduled[followUp].action()
        XCTAssertEqual(spy.paneIndexes.count, indexes)
        XCTAssertEqual(spy.shows.count, shows)
    }

    func testTheFollowUpDoesNotRunWhileNoSurfaceIsShown() {
        let model = makeModel()
        showRunningRow(model)
        let followUp = completeStatusChangeReload(model)
        model.surfaceDidHide(.window)
        let indexes = spy.paneIndexes.count
        spy.scheduled[followUp].action()
        XCTAssertEqual(spy.paneIndexes.count, indexes)
    }

    // MARK: - The first load of a conversation

    func testARunningRowsFirstLoadRunsIndexThenShow() {
        let model = makeModel()
        openWindow(model, agents: [agent(.idle)])
        model.rowClicked(.running(target: target))
        XCTAssertEqual(spy.paneIndexes.map(\.request), [.conversationsIndex])
        XCTAssertTrue(spy.shows.isEmpty)
        spy.paneIndexes[0].finish(succeeded: false)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "s1")])
    }

    func testAHistoryRowsFirstLoadRunsShowOnly() {
        let model = makeModel()
        openWindow(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertTrue(spy.paneIndexes.isEmpty)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "a")])
    }

    func testAnArchiveViewRowsFirstLoadRunsShowOnly() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["a"]))
        openWindow(model, delivering: ["a", "b"])
        model.archivedMenuItemChosen()
        model.rowClicked(.conversation(sessionID: "a"))
        XCTAssertTrue(spy.paneIndexes.isEmpty)
        XCTAssertEqual(spy.shows.map(\.request), [.conversationsShow(sessionID: "a")])
    }

    // MARK: - Triggers 2 and 3: the search, then show

    func testShowingTheWindowAgainReloadsARunningRowAfterItsSearch() {
        let model = makeModel()
        showRunningRow(model)
        model.windowDidBecomeKey()
        XCTAssertEqual(spy.shows.count, 1)
        spy.openIndexes.last?.finish(succeeded: true)
        XCTAssertEqual(spy.shows.count, 1, "not before the search result")
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertEqual(spy.shows.count, 2)
        XCTAssertEqual(spy.shows[1].request, .conversationsShow(sessionID: "s1"))
        XCTAssertEqual(spy.paneIndexes.count, 1, "the search caught the index up")
    }

    func testShowingThePopoverReloadsARunningRowAfterItsSearchFailure() {
        let model = makeModel()
        showRunningRow(model)
        model.surfaceDidHide(.window)
        model.layoutClicked(.right)
        model.surfaceDidShow(.window)
        spy.openIndexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(failed)
        XCTAssertEqual(spy.shows.count, 2, "a failed search also stands for the trigger's search")
    }

    func testShowFollowsTheIndexWhenTheSurfaceShownIndexFails() {
        let model = makeModel()
        showRunningRow(model)
        let searches = spy.searches.count
        model.windowDidBecomeKey()
        spy.openIndexes.last?.finish(succeeded: false)
        XCTAssertEqual(spy.searches.count, searches, "a failed open index runs no search")
        XCTAssertEqual(spy.shows.count, 2, "show follows the index")
    }

    func testShowingTheWindowAgainDoesNotReloadAHistoryRow() {
        let model = makeModel()
        openWindow(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        spy.shows[0].completion(showOK(showJSON("a", texts: ["hello"])))
        model.windowDidBecomeKey()
        spy.openIndexes.last?.finish(succeeded: true)
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertEqual(spy.shows.count, 1)
    }

    func testRefreshReloadsARunningRowAfterItsSearch() {
        let model = makeModel()
        showRunningRow(model)
        model.refresh()
        XCTAssertEqual(spy.shows.count, 1)
        spy.searches.last?.completion(failed)
        XCTAssertEqual(spy.shows.count, 2, "after the search, failed or not")
    }

    func testRefreshReloadsAHistoryRowAndAnArchiveViewRow() {
        let model = makeModel()
        model.marksDelivered(MarkLists(archived: ["b"]))
        openWindow(model, delivering: ["a", "b"])
        model.rowClicked(.conversation(sessionID: "a"))
        spy.shows[0].completion(showOK(showJSON("a", texts: ["hello"])))
        model.refresh()
        spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
        XCTAssertEqual(spy.shows.map(\.request).last, .conversationsShow(sessionID: "a"))
        XCTAssertEqual(spy.shows.count, 2)
        spy.shows[1].completion(showOK(showJSON("a", texts: ["hello"])))
        // Refresh needs its reconcile to finish before the next one; start
        // over with a fresh model for the Archive view.
        let archived = makeModel()
        openWindow(archived, delivering: ["a", "b"])
        archived.archivedMenuItemChosen()
        archived.rowClicked(.conversation(sessionID: "b"))
        spy.shows[0].completion(showOK(showJSON("b", texts: ["hello"])))
        archived.refresh()
        spy.searches.last?.completion(ok(resultJSON(["a", "b"])))
        XCTAssertEqual(spy.shows.count, 2)
        XCTAssertEqual(spy.shows[1].request, .conversationsShow(sessionID: "b"))
    }

    func testAReplacingSearchStandsForTheTriggersSearch() {
        let model = makeModel()
        showRunningRow(model)
        model.refresh()
        let refreshSearch = spy.searches.count
        // The search's result holds the Running row's conversation, so the
        // row stays listed.
        model.searchFor("needle")
        XCTAssertEqual(spy.searches.count, refreshSearch + 1, "Enter replaced Refresh's search")
        spy.searches.last?.completion(ok(resultJSON(["s1"])))
        XCTAssertEqual(spy.shows.count, 2, "show follows the first result received")
    }

    // MARK: - Collapsing triggers

    func testTriggersDuringAStatusChangeReloadCollapseIntoOneRerun() {
        let model = makeModel()
        showRunningRow(model)
        model.agentsUpdated([agent(.working)])
        XCTAssertEqual(spy.paneIndexes.count, 2)
        // While the index runs: another status change and Refresh.
        model.agentsUpdated([agent(.waiting)])
        model.refresh()
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertEqual(spy.paneIndexes.count, 2)
        XCTAssertEqual(spy.shows.count, 1)
        spy.paneIndexes[1].finish(succeeded: true)
        XCTAssertEqual(spy.shows.count, 2)
        // While show runs: one more status change.
        model.agentsUpdated([agent(.working)])
        XCTAssertEqual(spy.paneIndexes.count, 2)
        spy.shows[1].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(spy.paneIndexes.count, 3, "one rerun, index first")
        XCTAssertEqual(spy.shows.count, 2)
        spy.paneIndexes[2].finish(succeeded: true)
        XCTAssertEqual(spy.shows.count, 3)
        spy.shows[2].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(spy.paneIndexes.count, 3, "only one rerun")
    }

    /// §4.6: a status-change reload merged with other triggers still gets
    /// its follow-up, after the merged reload completes — whether the status
    /// change was the completed load or one of the merged triggers.
    func testAStatusChangeMergedWithOtherTriggersSchedulesTheFollowUpAfterTheRerun() {
        // The completed load was the status change; only Refresh arrived
        // during it.
        let model = makeModel()
        showRunningRow(model)
        model.agentsUpdated([agent(.working)])
        model.refresh()
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        spy.paneIndexes[1].finish(succeeded: true)
        spy.shows[1].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(scheduledFollowUps, 0, "not yet: the rerun is in flight")
        XCTAssertEqual(spy.paneIndexes.count, 3)
        spy.paneIndexes[2].finish(succeeded: true)
        spy.shows[2].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(scheduledFollowUps, 1, "after the merged reload completed")

        // The status change was merged into a Refresh reload.
        let other = makeModel()
        showRunningRow(other)
        other.refresh()
        other.agentsUpdated([agent(.working)])
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        spy.shows[1].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(scheduledFollowUps, 0)
        spy.paneIndexes[1].finish(succeeded: true)
        spy.shows[2].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(scheduledFollowUps, 1)
    }

    func testTriggersDuringARefreshReloadRerunWithIndexThenShow() {
        let model = makeModel()
        showRunningRow(model)
        model.refresh()
        // While Refresh's search is pending: two status changes.
        model.agentsUpdated([agent(.working)])
        model.agentsUpdated([agent(.idle)])
        XCTAssertEqual(spy.paneIndexes.count, 1, "collapsed while waiting for the search")
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertEqual(spy.shows.count, 2)
        spy.shows[1].completion(showOK(showJSON("s1", texts: ["hello", "hi"])))
        XCTAssertEqual(spy.paneIndexes.count, 2, "the rerun runs the index")
        XCTAssertEqual(spy.shows.count, 2)
        spy.paneIndexes[1].finish(succeeded: true)
        XCTAssertEqual(spy.shows.count, 3)
    }

    func testATriggerDuringTheFirstLoadRunsAfterIt() {
        let model = makeModel()
        openWindow(model, agents: [agent(.idle)])
        model.rowClicked(.running(target: target))
        model.agentsUpdated([agent(.working)])
        XCTAssertEqual(spy.paneIndexes.count, 1, "the first load is not cancelled")
        XCTAssertFalse(spy.paneIndexes[0].handle.isCancelled)
        spy.paneIndexes[0].finish(succeeded: true)
        spy.shows[0].completion(showOK(showJSON("s1", texts: ["hello"])))
        XCTAssertEqual(model.lastPaneRender, .load)
        XCTAssertEqual(spy.paneIndexes.count, 2, "the trigger runs after the first load")
        spy.paneIndexes[1].finish(succeeded: true)
        XCTAssertEqual(spy.shows.count, 2)
    }

    func testAResultArrivingAfterTheConversationChangedIsDropped() {
        let model = makeModel()
        showRunningRow(model)
        model.agentsUpdated([agent(.working)])
        spy.paneIndexes[1].finish(succeeded: true)
        model.rowClicked(.conversation(sessionID: "a"))
        // The stale reload result: as the History row's show, not in the
        // index would be the one-line error.
        spy.shows[1].completion(notInIndex)
        XCTAssertNil(model.paneLoadError)
        XCTAssertEqual(spy.shows.count, 3)
        spy.shows[2].completion(showOK(showJSON("a", texts: ["other"])))
        XCTAssertEqual(model.lastPaneRender, .load)
        XCTAssertEqual(spy.paneIndexes.count, 2, "nothing reruns for the dropped result")
    }

    func testARowWithoutASessionIDNeverReloads() {
        let model = makeModel()
        openWindow(model, agents: [agent(.idle, session: "")])
        model.rowClicked(.running(target: target))
        XCTAssertNotNil(model.list.selection)
        model.agentsUpdated([agent(.working, session: "")])
        model.refresh()
        spy.searches.last?.completion(ok(resultJSON(["a"])))
        XCTAssertTrue(spy.paneIndexes.isEmpty)
        XCTAssertTrue(spy.shows.isEmpty)
    }

    // MARK: - Applying the result

    func testAReloadKeepsTheContentAndHitsUntilItsResult() {
        let model = makeModel()
        showRunningRow(model, texts: ["a needle", "reply"])
        model.searchFor("needle")
        XCTAssertEqual(model.hits.count, 1)
        model.agentsUpdated([agent(.working)])
        spy.paneIndexes[1].finish(succeeded: true)
        XCTAssertEqual(model.hits.count, 1, "nothing is cleared while reloading")
        XCTAssertNil(model.paneLoadError)
        XCTAssertFalse(model.paneShowsNoConversation)
    }

    func testAFailedReloadKeepsTheConversationAndShowsNoError() {
        let failures = [failed, notInIndex, ok("not json")]
        for failure in failures {
            let model = makeModel()
            showRunningRow(model, texts: ["a needle", "reply"])
            model.searchFor("needle")
            model.agentsUpdated([agent(.working)])
            spy.paneIndexes[1].finish(succeeded: true)
            spy.shows[1].completion(failure)
            XCTAssertNil(model.paneLoadError, "\(failure)")
            XCTAssertFalse(model.paneShowsNoConversation)
            XCTAssertEqual(model.hits.count, 1)
            XCTAssertEqual(model.lastPaneRender, .load, "the page is not touched")
        }
    }

    func testAFailedReloadKeepsNoConversationToShow() {
        let model = makeModel()
        openWindow(model, agents: [agent(.idle)])
        model.rowClicked(.running(target: target))
        spy.paneIndexes[0].finish(succeeded: true)
        spy.shows[0].completion(notInIndex)
        XCTAssertTrue(model.paneShowsNoConversation)
        model.agentsUpdated([agent(.working)])
        XCTAssertTrue(model.paneShowsNoConversation, "kept while reloading")
        spy.paneIndexes[1].finish(succeeded: true)
        spy.shows[1].completion(failed)
        XCTAssertTrue(model.paneShowsNoConversation)
        XCTAssertNil(model.paneLoadError)
    }

    func testASuccessfulReloadShowsTheConversationInsteadOfNoConversationToShow() {
        let model = makeModel()
        openWindow(model, agents: [agent(.idle)])
        model.rowClicked(.running(target: target))
        spy.paneIndexes[0].finish(succeeded: true)
        spy.shows[0].completion(notInIndex)
        model.agentsUpdated([agent(.working)])
        spy.paneIndexes[1].finish(succeeded: true)
        spy.shows[1].completion(showOK(showJSON("s1", texts: ["first prompt"])))
        XCTAssertFalse(model.paneShowsNoConversation)
        XCTAssertNil(model.paneLoadError)
        XCTAssertEqual(model.lastPaneRender, .load, "shown from the start")
    }

    /// Reload once more with `texts` (trigger 1, full procedure).
    private func reload(_ model: MainSurfaceModel, texts: [String], updatedAt: Int64? = 9_000,
                        status: AgentStatus) {
        model.agentsUpdated([agent(status)])
        spy.paneIndexes.last?.finish(succeeded: true)
        spy.shows.last?.completion(showOK(showJSON("s1", texts: texts, updatedAt: updatedAt)))
    }

    func testTheUpdateFollowsHowTheMessagesChanged() {
        let model = makeModel()
        showRunningRow(model, texts: ["hello", "hi"])
        reload(model, texts: ["hello", "hi"], status: .working)
        XCTAssertEqual(model.lastPaneRender, .update(.unchanged))
        reload(model, texts: ["hello", "hi", "next", "answer"], status: .idle)
        XCTAssertEqual(model.lastPaneRender, .update(.appended(firstNewIndex: 2)))
        reload(model, texts: ["hello", "edited", "next"], status: .working)
        XCTAssertEqual(model.lastPaneRender, .update(.replaced(keptIndices: [0: 0, 2: 2])))
    }

    func testAppendingKeepsTheCurrentHitAndAddsToTheCount() {
        let model = makeModel()
        showRunningRow(model, texts: ["needle one", "x", "needle two"])
        model.searchFor("needle")
        XCTAssertEqual(model.matchRow?.text, "Match 2 of 2")
        model.navigateToOlderHit()
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 2")
        reload(model, texts: ["needle one", "x", "needle two", "needle three"], status: .working)
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 3", "N stays, M grows")
        reload(model, texts: ["needle one", "x", "needle two", "needle three"], status: .idle)
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 3", "unchanged messages keep the position too")
    }

    func testRenderingAgainOrHavingNoHitBeforeMovesToTheLatestHit() {
        let model = makeModel()
        showRunningRow(model, texts: ["needle one", "x", "needle two"])
        model.searchFor("needle")
        model.navigateToOlderHit()
        XCTAssertEqual(model.matchRow?.text, "Match 1 of 2")
        reload(model, texts: ["needle one", "changed", "needle two"], status: .working)
        XCTAssertEqual(model.matchRow?.text, "Match 2 of 2", "rendered again: the latest occurrence")

        let fresh = makeModel()
        showRunningRow(fresh, texts: ["hello", "hi"])
        fresh.searchFor("needle")
        XCTAssertEqual(fresh.matchRow, .noMatches, "no hit: the row says so")
        reload(fresh, texts: ["hello", "hi", "needle a", "needle b"], status: .working)
        XCTAssertEqual(fresh.matchRow?.text, "Match 2 of 2", "no hit before: the latest occurrence")
    }

    func testTheElapsedTimeComesFromShowsUpdatedAt() {
        let model = makeModel()
        openWindow(model, agents: [agent(.idle)])
        model.rowClicked(.running(target: target))
        spy.paneIndexes[0].finish(succeeded: true)
        spy.shows[0].completion(showOK(showJSON("s1", texts: ["hello"], updatedAt: now - 120)))
        XCTAssertEqual(model.paneElapsedText, ElapsedTime.format(seconds: 120), "first load")
        reload(model, texts: ["hello", "hi"], updatedAt: now - 30, status: .working)
        XCTAssertEqual(model.paneElapsedText, ElapsedTime.format(seconds: 30), "reload")
    }

    func testWithoutUpdatedAtTheSearchResultsValueIsUsed() {
        let model = makeModel()
        openWindow(model, delivering: ["a"])
        model.rowClicked(.conversation(sessionID: "a"))
        spy.shows[0].completion(showOK(showJSON("a", texts: ["hello"], updatedAt: nil)))
        // `resultJSON` gives every conversation `updated_at` 1.
        XCTAssertEqual(model.paneElapsedText, ElapsedTime.format(seconds: now - 1))
    }

    // MARK: - Helpers

    private func pump(timeout: TimeInterval = 3, until condition: () -> Bool) {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline, !condition() {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
    }
}
