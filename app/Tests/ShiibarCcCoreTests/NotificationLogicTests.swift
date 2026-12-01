import XCTest
@testable import ShiibarCcCore

final class NotificationLogicTests: XCTestCase {
    private func agent(target: String, status: AgentStatus, unreviewed: Bool) -> Agent {
        Agent(
            target: target,
            status: status,
            unreviewed: unreviewed,
            sessionId: "s-\(target)",
            cwd: "/c",
            task: nil,
            message: nil,
            since: 0,
            lastSeen: 0
        )
    }

    // ---- Notification content (§4.5) ----

    func testWaitingContentUsesLabelInTitleAndMessageAsSubtitleAndTaskAsBody() {
        let content = NotificationContentBuilder.build(
            status: .waiting,
            label: "shiibar-cc",
            message: "Claude needs your permission",
            task: "implement the docs build",
            lastAssistantMessage: nil
        )
        XCTAssertEqual(content.title, "Waiting for you — shiibar-cc")
        XCTAssertEqual(content.subtitle, "Claude needs your permission")
        XCTAssertEqual(content.body, "implement the docs build")
    }

    func testWaitingContentOmitsSubtitleAndBodyEntirelyWhenAbsent() {
        let content = NotificationContentBuilder.build(
            status: .waiting,
            label: "shiibar-cc",
            message: nil,
            task: nil,
            lastAssistantMessage: nil
        )
        XCTAssertEqual(content.title, "Waiting for you — shiibar-cc")
        XCTAssertNil(content.subtitle)
        XCTAssertNil(content.body)
    }

    func testDoneContentUsesLabelInTitleAndLastAssistantMessageAsBodyAndNeverHasASubtitle() {
        let content = NotificationContentBuilder.build(
            status: .idle,
            label: "shiibar-cc",
            message: "should be ignored for done",
            task: "implement the docs build",
            lastAssistantMessage: "Done. All 54 tests pass."
        )
        XCTAssertEqual(content.title, "Done — shiibar-cc")
        XCTAssertNil(content.subtitle, "done never has a subtitle (§4.5)")
        XCTAssertEqual(content.body, "Done. All 54 tests pass.")
    }

    func testDoneContentFallsBackToTaskWhenLastAssistantMessageIsAbsent() {
        let content = NotificationContentBuilder.build(
            status: .idle,
            label: "shiibar-cc",
            message: nil,
            task: "implement the docs build",
            lastAssistantMessage: nil
        )
        XCTAssertEqual(content.body, "implement the docs build")
    }

    func testDoneContentOmitsBodyEntirelyWhenNeitherLastAssistantMessageNorTaskIsPresent() {
        let content = NotificationContentBuilder.build(
            status: .idle,
            label: "shiibar-cc",
            message: nil,
            task: nil,
            lastAssistantMessage: nil
        )
        XCTAssertNil(content.body)
    }

    // ---- UnreviewedEdgeTracker: rising-edge detection + de-dup ----

    func testFirstObservationOfAnUnreviewedAgentIsARisingEdge() {
        let tracker = UnreviewedEdgeTracker()
        let edges = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        XCTAssertEqual(edges, [UnreviewedEdge(target: "t", status: .waiting)])
    }

    func testRepeatedObservationOfTheSameStillUnreviewedAgentDoesNotFireAgain() {
        // This is the DESIGN.md §4.5 "de-dupe via fired record" requirement:
        // a snapshot and a later reconcile both reporting the same
        // still-unreviewed agent must only notify once.
        let tracker = UnreviewedEdgeTracker()
        _ = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        let secondEdges = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        XCTAssertTrue(secondEdges.isEmpty)
    }

    func testUnreviewedGoingFalseThenTrueAgainIsANewRisingEdge() {
        let tracker = UnreviewedEdgeTracker()
        _ = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        _ = tracker.observe(agents: [agent(target: "t", status: .working, unreviewed: false)])
        let edges = tracker.observe(agents: [agent(target: "t", status: .idle, unreviewed: true)])
        XCTAssertEqual(edges, [UnreviewedEdge(target: "t", status: .idle)])
    }

    // ---- Baseline (first-snapshot) seeding (§4.5 2026-07-05 addendum) ----

    func testBaselineSnapshotWithPreExistingUnreviewedFiresNoEdges() {
        let tracker = UnreviewedEdgeTracker()
        let edges = tracker.observe(
            agents: [agent(target: "t", status: .waiting, unreviewed: true)],
            baseline: true
        )
        XCTAssertTrue(edges.isEmpty, "the launch baseline must not re-notify a pre-existing unreviewed entry")
        XCTAssertEqual(tracker.trackedTargets, ["t"], "baseline still seeds the tracked set, just without firing")
    }

    func testFirstSnapshotAfterTheDaemonsStartupReconcileShowsTheDotWithoutNotifying() {
        // DESIGN.md §4.2 "running reconcile": the daemon answers the first
        // snapshot only after its startup reconcile, so a session that
        // started waiting while no app ran arrives already unreviewed in
        // that snapshot. It is the launch baseline: no notification, and
        // the row shows the unreviewed dot.
        let line = """
        {"event":"snapshot","agents":[{"target":"process:48213","status":"waiting","unreviewed":true,\
        "session_id":"s","cwd":"/Users/example/a","message":"permission prompt","since":1,"last_seen":1}],\
        "reconcile":{"complete":true,"permission_denied":[],"error":null,"finished_at":1}}
        """
        guard case .snapshot(let agents, _, _) = try? JSONDecoder().decode(SubscribeEvent.self, from: Data(line.utf8))
        else {
            return XCTFail("expected snapshot")
        }
        let tracker = UnreviewedEdgeTracker()
        XCTAssertTrue(tracker.observe(agents: agents, baseline: true).isEmpty, "not notified")
        let row = UnifiedListBuilder.runningRows(
            agents: agents, results: nil, isFiltered: false, now: 1, home: "/Users/example")
        XCTAssertEqual(row.map(\.symbol), [.status(.waiting, unreviewed: true, star: .unavailable)],
                       "the orange state with the dot")
    }

    func testBaselineSeededEntryDroppingThenRisingAgainLaterFires() {
        let tracker = UnreviewedEdgeTracker()
        _ = tracker.observe(
            agents: [agent(target: "t", status: .waiting, unreviewed: true)],
            baseline: true
        )
        _ = tracker.observe(agents: [agent(target: "t", status: .working, unreviewed: false)])
        let edges = tracker.observe(agents: [agent(target: "t", status: .idle, unreviewed: true)])
        XCTAssertEqual(edges, [UnreviewedEdge(target: "t", status: .idle)])
    }

    func testSecondSnapshotAfterBaselineFiresForANewUnreviewedEntry() {
        // A reconnect snapshot is not the launch baseline, so it must keep
        // the ordinary rising-edge behavior (DESIGN.md §4.5: "reconnect
        // snapshot / reconcile" edges still fire).
        let tracker = UnreviewedEdgeTracker()
        _ = tracker.observe(
            agents: [agent(target: "t", status: .waiting, unreviewed: true)],
            baseline: true
        )
        let edges = tracker.observe(agents: [
            agent(target: "t", status: .waiting, unreviewed: true),
            agent(target: "u", status: .idle, unreviewed: true),
        ])
        XCTAssertEqual(edges, [UnreviewedEdge(target: "u", status: .idle)])
    }

    func testLiveEventRisingEdgeAfterBaselineFires() {
        let tracker = UnreviewedEdgeTracker()
        _ = tracker.observe(
            agents: [agent(target: "t", status: .working, unreviewed: false)],
            baseline: true
        )
        let edges = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        XCTAssertEqual(edges, [UnreviewedEdge(target: "t", status: .waiting)])
    }

    func testForgetAllowsTheSameTargetToRiseAgainAsANewEdge() {
        let tracker = UnreviewedEdgeTracker()
        _ = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        tracker.forget(target: "t")
        let edges = tracker.observe(agents: [agent(target: "t", status: .waiting, unreviewed: true)])
        XCTAssertEqual(edges, [UnreviewedEdge(target: "t", status: .waiting)])
    }

    // ---- Delayed re-check (§4.5/§8.16: no foreground suppression) ----

    func testDelayedNotificationFiresOnlyWhenStillUnreviewed() {
        XCTAssertTrue(DelayedNotificationDecision.shouldNotify(currentlyUnreviewed: true))
        XCTAssertFalse(DelayedNotificationDecision.shouldNotify(currentlyUnreviewed: false))
    }

    // ---- Notification sound policy (§4.5/§8.26/§8.27: Mute Banners is
    // gone, the banner always delivers — only the attached sound is gated by
    // Mute Sound and the event's own Waiting/Done sound choice) ----

    func testWaitingEdgeUsesWaitingSoundWhenNotMuted() {
        let name = NotificationSoundPolicy.soundName(
            status: .waiting, waitingSoundName: "Ping", doneSoundName: "Glass", muted: false
        )
        XCTAssertEqual(name, "Ping")
    }

    func testDoneEdgeUsesDoneSoundWhenNotMuted() {
        let name = NotificationSoundPolicy.soundName(
            status: .idle, waitingSoundName: "Ping", doneSoundName: "Glass", muted: false
        )
        XCTAssertEqual(name, "Glass")
    }

    func testMutedSuppressesTheSoundRegardlessOfStatus() {
        XCTAssertNil(NotificationSoundPolicy.soundName(
            status: .waiting, waitingSoundName: "Ping", doneSoundName: "Glass", muted: true
        ))
        XCTAssertNil(NotificationSoundPolicy.soundName(
            status: .idle, waitingSoundName: "Ping", doneSoundName: "Glass", muted: true
        ))
    }

    /// §4.5 "desktop notifications": an entry that only changed its target
    /// is not a new rise; a later fall and rise under the new target is.
    func testRekeyMovesTheFiredRecordToTheNewTarget() {
        let tracker = UnreviewedEdgeTracker()
        tracker.observe(agents: [agent(target: "process:1", status: .idle, unreviewed: true)])
        tracker.rekey(from: "process:1", to: "ghostty:/dev/ttys001")
        XCTAssertEqual(tracker.observe(agents: [agent(target: "ghostty:/dev/ttys001", status: .idle, unreviewed: true)]), [])
        XCTAssertEqual(tracker.trackedTargets, ["ghostty:/dev/ttys001"])
        tracker.observe(agents: [agent(target: "ghostty:/dev/ttys001", status: .idle, unreviewed: false)])
        XCTAssertEqual(tracker.observe(agents: [agent(target: "ghostty:/dev/ttys001", status: .idle, unreviewed: true)]).map(\.target),
                       ["ghostty:/dev/ttys001"])
        // A rekey of a target that is not unreviewed records nothing.
        tracker.rekey(from: "process:9", to: "process:10")
        XCTAssertFalse(tracker.trackedTargets.contains("process:10"))
    }

    // ---- Cleanup rule ----

    func testCleanupSweepsForEveryReasonExceptSessionEndAndRekey() {
        XCTAssertFalse(NotificationCleanupRule.shouldSweep(onRemovalReason: .sessionEnd))
        XCTAssertFalse(NotificationCleanupRule.shouldSweep(onRemovalReason: .rekey),
                       "a rekey keeps delivered notifications: the entry lives on (§4.5)")
        XCTAssertTrue(NotificationCleanupRule.shouldSweep(onRemovalReason: .stale))
        XCTAssertTrue(NotificationCleanupRule.shouldSweep(onRemovalReason: .remove))
        XCTAssertTrue(NotificationCleanupRule.shouldSweep(onRemovalReason: .prune))
        XCTAssertTrue(NotificationCleanupRule.shouldSweep(onRemovalReason: .unknown))
    }
}
