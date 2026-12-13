import XCTest

@testable import ShiibarCcCore

/// Popover / window sizes, the message line and the row-verb outcomes
/// (M44 T1; DESIGN.md §4.5, §4.6 "message line", §9).
final class MainSurfaceTests: XCTestCase {
    // MARK: - §9 constants

    func testConstantsMatchSection9() {
        XCTAssertEqual(PopoverHeight.initial, 640)
        XCTAssertEqual(PopoverHeight.minimum, 300)
        XCTAssertEqual(PopoverHeight.dragHandleHeight, 8)
        XCTAssertEqual(PopoverHeight.snapDistance, 12)
        XCTAssertEqual(MainWindowMetrics.initialWidth, 420)
        XCTAssertEqual(MainWindowMetrics.initialHeight, 640)
        XCTAssertEqual(MainWindowMetrics.minimumWidth, 360)
        XCTAssertEqual(MainWindowMetrics.minimumHeight, 300)
        XCTAssertEqual(MainWindowMetrics.rightLayoutMinimumWidth, 520)
        XCTAssertEqual(BottomPane.bandThickness, 9)
        XCTAssertEqual(BottomPane.gripLength, 28)
        XCTAssertEqual(BottomPane.gripThickness, 3)
        XCTAssertEqual(BottomPane.defaultFraction, 0.5)
        XCTAssertEqual(BottomPane.snapDistance, 28)
        XCTAssertEqual(BottomPane.dragStartDistance, 4)
        XCTAssertEqual(MainSurfaceRefresh.elapsedIntervalSeconds, 60)
        XCTAssertEqual(MainSurfaceRefresh.endedRowSecondRefetchSeconds, 2, "§9 second refetch after a Running row ends")
        XCTAssertEqual(MessageTransient.displaySeconds, 2)
        XCTAssertEqual(RecentDisplayLimit.maxRows, 100, "§9 Recent row cap")
        XCTAssertFalse(WindowKeepOnTop.defaultEnabled)
        XCTAssertEqual(MainSurfaceDefaultsKeys.popoverHeight, "cc.shiibar.popoverHeight")
        XCTAssertEqual(MainSurfaceDefaultsKeys.windowKeepOnTop, "cc.shiibar.windowKeepOnTop")
        XCTAssertEqual(MainSurfaceDefaultsKeys.collapsedSections, "cc.shiibar.collapsedSections")
        XCTAssertEqual(MainSurfaceDefaultsKeys.mainWindowFrameAutosaveName, "cc.shiibar.mainWindow")
        XCTAssertEqual(MainSurfaceDefaultsKeys.surfaceForm, "cc.shiibar.surfaceForm")
        XCTAssertEqual(MainSurfaceDefaultsKeys.paneLayout, "cc.shiibar.paneLayout")
        XCTAssertEqual(MainSurfaceDefaultsKeys.bottomPaneSize, "cc.shiibar.bottomPaneSize")
        XCTAssertEqual(MainSurfaceDefaultsKeys.bottomPaneFraction, "cc.shiibar.bottomPaneFraction")
    }

    /// §9: the window's minimum width follows the layout (the right layout
    /// needs both columns' minimums); the initial width rises to it.
    func testWindowWidthsPerLayout() {
        XCTAssertEqual(MainWindowMetrics.minimumWidth(for: .bottom), 360)
        XCTAssertEqual(MainWindowMetrics.minimumWidth(for: .right), 520)
        XCTAssertEqual(MainWindowMetrics.initialWidth(for: .bottom), 420)
        XCTAssertEqual(MainWindowMetrics.initialWidth(for: .right), 520)
    }

    // MARK: - Window minimum size (§9)

    /// Width and height clamp independently: below the minimum rises to it,
    /// at or above it stays.
    func testClampedFrameSize() {
        let minimum = CGSize(width: 360, height: 352)
        let cases: [(String, CGSize, CGSize)] = [
            ("both below", CGSize(width: 80, height: 90), CGSize(width: 360, height: 352)),
            ("width below", CGSize(width: 359, height: 500), CGSize(width: 360, height: 500)),
            ("height below", CGSize(width: 500, height: 351), CGSize(width: 500, height: 352)),
            ("at the minimum", CGSize(width: 360, height: 352), CGSize(width: 360, height: 352)),
            ("above", CGSize(width: 900, height: 700), CGSize(width: 900, height: 700)),
        ]
        for (name, proposed, expected) in cases {
            XCTAssertEqual(MainWindowMetrics.clampedFrameSize(proposed, minimumFrameSize: minimum), expected, name)
        }
    }

    /// A remembered frame below the minimum grows to it with its top-left
    /// corner in place (AppKit's origin is the bottom left); one that fits
    /// stays as it is.
    func testFrameRaisedToMinimumKeepsTheTopLeftCorner() {
        let minimum = CGSize(width: 360, height: 352)
        let small = CGRect(x: 100, y: 500, width: 90, height: 200)
        let raised = MainWindowMetrics.frameRaisedToMinimum(small, minimumFrameSize: minimum)
        XCTAssertEqual(raised.size, minimum)
        XCTAssertEqual(raised.minX, small.minX)
        XCTAssertEqual(raised.maxY, small.maxY, "the top edge stays")
        let narrow = CGRect(x: 10, y: 20, width: 200, height: 640)
        XCTAssertEqual(MainWindowMetrics.frameRaisedToMinimum(narrow, minimumFrameSize: minimum),
                       CGRect(x: 10, y: 20, width: 360, height: 640))
        let fits = CGRect(x: 10, y: 20, width: 420, height: 640)
        XCTAssertEqual(MainWindowMetrics.frameRaisedToMinimum(fits, minimumFrameSize: minimum), fits)
    }

    // MARK: - Surface form (§4.5 "surface form")

    func testSurfaceFormDefaultsToThePopover() {
        XCTAssertEqual(SurfaceForm.defaultForm, .popover)
    }

    /// A missing value and an invalid one (not a string, or a string naming
    /// no form) read as the popover form; the two forms read as themselves.
    func testSurfaceFormFromStoredValue() {
        let cases: [(String, Any?, SurfaceForm)] = [
            ("missing", nil, .popover),
            ("popover", "popover", .popover),
            ("window", "window", .window),
            ("unknown string", "floating", .popover),
            ("wrong case", "Window", .popover),
            ("empty string", "", .popover),
            ("number", 1, .popover),
            ("boolean", true, .popover),
            ("array", ["window"], .popover),
        ]
        for (name, stored, expected) in cases {
            XCTAssertEqual(SurfaceForm.fromStored(stored), expected, name)
        }
        XCTAssertEqual(SurfaceForm.window.rawValue, "window")
        XCTAssertEqual(SurfaceForm.popover.rawValue, "popover")
    }

    // MARK: - Pane layout and bottom pane (§4.5 "pane layout" / "bottom pane")

    func testPaneLayoutFromStoredValue() {
        XCTAssertEqual(PaneLayout.windowDefault, .right)
        let cases: [(String, Any?, PaneLayout)] = [
            ("missing", nil, .right),
            ("right", "right", .right),
            ("bottom", "bottom", .bottom),
            ("unknown string", "left", .right),
            ("wrong case", "Bottom", .right),
            ("number", 1, .right),
        ]
        for (name, stored, expected) in cases {
            XCTAssertEqual(PaneLayout.fromStored(stored), expected, name)
        }
    }

    func testPaneSizeFromStoredValue() {
        XCTAssertEqual(PaneSize.defaultSize, .normal)
        let cases: [(String, Any?, PaneSize)] = [
            ("missing", nil, .normal),
            ("minimized", "minimized", .minimized),
            ("normal", "normal", .normal),
            ("maximized", "maximized", .maximized),
            ("unknown string", "huge", .normal),
            ("boolean", true, .normal),
        ]
        for (name, stored, expected) in cases {
            XCTAssertEqual(PaneSize.fromStored(stored), expected, name)
        }
    }

    /// ⌄ / ⌘↓ and ⌃ / ⌘↑ move one step; the ends stay.
    func testPaneSizeSteps() {
        XCTAssertEqual(PaneSize.maximized.steppedDown, .normal)
        XCTAssertEqual(PaneSize.normal.steppedDown, .minimized)
        XCTAssertEqual(PaneSize.minimized.steppedDown, .minimized)
        XCTAssertEqual(PaneSize.minimized.steppedUp, .normal)
        XCTAssertEqual(PaneSize.normal.steppedUp, .maximized)
        XCTAssertEqual(PaneSize.maximized.steppedUp, .maximized)
    }

    func testBottomPaneFractionFromStoredValue() {
        let cases: [(String, Any?, Double?)] = [
            ("missing", nil, nil),
            ("inside", 0.3, 0.3),
            ("one", 1, 1),
            ("zero", 0, nil),
            ("above one", 1.2, nil),
            ("negative", -0.5, nil),
            ("boolean", true, nil),
            ("string", "0.5", nil),
        ]
        for (name, stored, expected) in cases {
            XCTAssertEqual(BottomPane.fractionFromStored(stored), expected, name)
        }
    }

    func testBottomPaneHeightPerStep() {
        // Area 600, minimum (band + title row) 50.
        XCTAssertEqual(BottomPane.height(size: .minimized, fraction: 0.5, area: 600, minimumHeight: 50), 9)
        XCTAssertEqual(BottomPane.height(size: .maximized, fraction: 0.5, area: 600, minimumHeight: 50), 600)
        XCTAssertEqual(BottomPane.height(size: .normal, fraction: 0.5, area: 600, minimumHeight: 50), 300)
        XCTAssertEqual(BottomPane.height(size: .normal, fraction: 0.05, area: 600, minimumHeight: 50), 50,
                       "never below the band and the title row")
        XCTAssertEqual(BottomPane.height(size: .normal, fraction: 1, area: 600, minimumHeight: 50), 600)
        XCTAssertEqual(BottomPane.height(size: .normal, fraction: 0.5, area: 40, minimumHeight: 50), 40,
                       "never above the area")
        XCTAssertEqual(BottomPane.height(size: .minimized, fraction: 0.5, area: 5, minimumHeight: 50), 5)
    }

    /// A release near the bottom minimizes, near the top maximizes, else
    /// the pane stops where it was released.
    func testBottomPaneRelease() {
        let cases: [(String, Double, PaneSize, Double?)] = [
            ("near the bottom", 77, .minimized, nil),
            ("just outside the bottom snap", 78, .normal, 78.0 / 600),
            ("middle", 300, .normal, 0.5),
            ("just outside the top snap", 572, .normal, 572.0 / 600),
            ("near the top", 573, .maximized, nil),
        ]
        for (name, height, size, fraction) in cases {
            let result = BottomPane.release(height: height, area: 600, minimumHeight: 50)
            XCTAssertEqual(result.size, size, name)
            XCTAssertEqual(result.fraction, fraction, name)
        }
        XCTAssertEqual(BottomPane.release(height: 10, area: 0, minimumHeight: 50).size, .normal, "no area")
    }

    /// During a band drag the pane follows the pointer but never gets lower
    /// than the band and the title row, so the title row is never cut; the
    /// release still reads the pointer, so a drag below it minimizes.
    func testBottomPaneDragDisplayHeightStopsAtTheTitleRow() {
        let cases: [(String, Double, Double)] = [
            ("below the title row", 20, 50),
            ("at the band only", 9, 50),
            ("at the title row", 50, 50),
            ("above it", 300, 300),
            ("past the top", 700, 600),
        ]
        for (name, pointer, shown) in cases {
            XCTAssertEqual(
                BottomPane.dragDisplayHeight(pointerHeight: pointer, area: 600, minimumHeight: 50), shown, name)
        }
        XCTAssertEqual(
            BottomPane.dragDisplayHeight(pointerHeight: 20, area: 30, minimumHeight: 50), 30,
            "an area lower than the title row: the area")
        XCTAssertEqual(
            BottomPane.release(height: 20, area: 600, minimumHeight: 50).size, .minimized,
            "releasing the pointer below the title row still minimizes")
    }

    func testBottomPaneStepAnimationDuration() {
        XCTAssertEqual(BottomPane.stepAnimationDuration, 0.18)
    }

    /// The operations that change the step or the remembered height move
    /// the split gradually; a drag in progress, a layout switch, a change
    /// without a cause (a window resize, a text size change, the first
    /// appearance) and "Reduce motion" move it at once.
    func testBottomPaneStepAnimationPerCause() {
        let cases: [(String, PaneChangeCause?, Double?)] = [
            ("step buttons", .stepButton, 0.18),
            ("step keys", .stepKey, 0.18),
            ("click on the minimized band", .bandClick, 0.18),
            ("band double click", .bandDoubleClick, 0.18),
            ("title row double click", .titleDoubleClick, 0.18),
            ("band release", .bandRelease, 0.18),
            ("band drag in progress", .bandDrag, nil),
            ("layout switch", .layoutSwitch, nil),
            ("no cause", nil, nil),
        ]
        for (name, cause, expected) in cases {
            XCTAssertEqual(BottomPane.stepAnimationDuration(for: cause, reduceMotion: false), expected, name)
            XCTAssertNil(BottomPane.stepAnimationDuration(for: cause, reduceMotion: true), "\(name), reduce motion")
        }
    }

    // MARK: - Popover height

    func testHeightToOpen() {
        let cases: [(String, Double?, Double, Double)] = [
            ("nothing stored -> initial", nil, 1000, 640),
            ("zero stored -> initial", 0, 1000, 640),
            ("stored within range", 500, 1000, 500),
            ("stored below minimum", 200, 1000, 300),
            ("stored at minimum", 300, 1000, 300),
            ("stored above maximum opens at maximum", 1200, 900, 900),
            ("initial above maximum", nil, 600, 600),
            ("display shorter than minimum: fit the display", 500, 250, 250),
        ]
        for (name, stored, maximum, expected) in cases {
            XCTAssertEqual(PopoverHeight.heightToOpen(stored: stored, maximum: maximum), expected, name)
        }
    }

    func testClamp() {
        XCTAssertEqual(PopoverHeight.clamp(299, maximum: 900), 300)
        XCTAssertEqual(PopoverHeight.clamp(300, maximum: 900), 300)
        XCTAssertEqual(PopoverHeight.clamp(900, maximum: 900), 900)
        XCTAssertEqual(PopoverHeight.clamp(901, maximum: 900), 900)
    }

    func testSnapRangeBoundaries() {
        let cases: [(Double, Bool)] = [
            (627.9, false), (628, true), (635, true), (640, true), (645, true), (652, true), (652.1, false),
        ]
        for (height, inRange) in cases {
            XCTAssertEqual(PopoverHeight.isInSnapRange(height), inRange, "\(height)")
        }
    }

    func testDragFollowsSnapsAndFiresHapticOnEntry() {
        var drag = PopoverHeightDrag(startHeight: 500)
        struct Step { let delta: Double; let height: Double; let haptic: Bool }
        let steps = [
            Step(delta: 50, height: 550, haptic: false),
            Step(delta: 127.9, height: 627.9, haptic: false),
            Step(delta: 128, height: 640, haptic: true),    // enters at 628
            Step(delta: 145, height: 640, haptic: false),   // stays snapped
            Step(delta: 152, height: 640, haptic: false),   // 652: still inside
            Step(delta: 152.1, height: 652.1, haptic: false), // leaves: follows again
            Step(delta: 150, height: 640, haptic: true),    // enters again
            Step(delta: -400, height: 300, haptic: false),  // clamped to the minimum
            Step(delta: 900, height: 1000, haptic: false),  // clamped to the maximum
        ]
        for step in steps {
            let haptic = drag.update(dragDelta: step.delta, maximum: 1000)
            XCTAssertEqual(drag.height, step.height, accuracy: 0.0001, "delta \(step.delta)")
            XCTAssertEqual(haptic, step.haptic, "delta \(step.delta)")
        }
    }

    func testDragStartingInsideTheRangeDoesNotFireUntilReEntry() {
        var drag = PopoverHeightDrag(startHeight: 640)
        XCTAssertFalse(drag.update(dragDelta: 5, maximum: 1000))
        XCTAssertEqual(drag.height, 640)
        XCTAssertFalse(drag.update(dragDelta: 40, maximum: 1000))
        XCTAssertEqual(drag.height, 680)
        XCTAssertTrue(drag.update(dragDelta: 0, maximum: 1000))
    }

    func testOnlyAChangedHeightIsPersisted() {
        // A click without a drag (the popover shown display-clamped at 900
        // while 1200 is stored): nothing to persist (§9).
        var click = PopoverHeightDrag(startHeight: 900)
        XCTAssertNil(click.heightToPersist)
        _ = click.update(dragDelta: 0, maximum: 900)
        XCTAssertNil(click.heightToPersist, "a zero-travel drag changes nothing")
        // Dragging further down at the maximum is clamped back to the start.
        _ = click.update(dragDelta: 80, maximum: 900)
        XCTAssertNil(click.heightToPersist)

        var drag = PopoverHeightDrag(startHeight: 500)
        _ = drag.update(dragDelta: 30, maximum: 1000)
        XCTAssertEqual(drag.heightToPersist, 530)
    }

    // MARK: - Message line (§4.6 priority)

    /// §4.6 "message line": `Refreshing…` (a Refresh in flight) > index
    /// progress > error > a finished Refresh's transient.
    func testMessageLinePriority() {
        let progress = (done: 340, total: 4200)
        let cases: [(String, (done: Int, total: Int)?, MessageLineError?, MessageTransient?, String?)] = [
            ("nothing -> hidden", nil, nil, nil, nil),
            ("refreshing beats progress and error", progress, .searchFailed, .refreshing, "Refreshing…"),
            ("refreshing beats progress", progress, nil, .refreshing, "Refreshing…"),
            ("refreshing beats error", nil, .indexFailed, .refreshing, "Refreshing…"),
            ("progress beats error", progress, .searchFailed, nil, "Indexing 340 of 4,200…"),
            ("progress beats refresh done", progress, nil, .refreshDone, "Indexing 340 of 4,200…"),
            ("progress beats refresh failed", progress, nil, .refreshFailed, "Indexing 340 of 4,200…"),
            ("error beats refresh done", nil, .indexFailed, .refreshDone, "Indexing failed"),
            ("search error beats refresh failed", nil, .searchFailed, .refreshFailed, "Search failed"),
            ("refreshing", nil, nil, .refreshing, "Refreshing…"),
            ("refresh done", nil, nil, .refreshDone, "✓ Refresh done"),
            ("refresh failed", nil, nil, .refreshFailed, "Refresh failed"),
        ]
        for (name, progress, error, transient, expected) in cases {
            XCTAssertEqual(MessageLine.text(indexProgress: progress, error: error, transient: transient), expected, name)
        }
    }

    // MARK: - Refresh outcome (§4.6 "search field" table)

    /// Every row of the §4.6 table: search success or failure × a
    /// reconcile that succeeded, hit the Automation (TCC) denial, or failed
    /// (a failed gather, or no answer).
    func testRefreshOutcomeTable() {
        func status(complete: Bool = true, denied: [String] = [], error: String? = nil) -> ReconcileStatus {
            ReconcileStatus(complete: complete, permissionDenied: denied, error: error, finishedAt: 1)
        }
        struct Case {
            let name: String
            let searchSucceeded: Bool
            let reconcile: ReconcileRequestOutcome
            let transient: MessageTransient?
            let warning: Bool
        }
        let cases = [
            Case(name: "search ok, complete round", searchSucceeded: true, reconcile: .answered(status()),
                 transient: .refreshDone, warning: false),
            Case(name: "search ok, incomplete round", searchSucceeded: true,
                 reconcile: .answered(status(complete: false)), transient: .refreshDone, warning: false),
            Case(name: "search ok, reconcile TCC", searchSucceeded: true,
                 reconcile: .answered(status(complete: false, denied: ["apple-terminal"])),
                 transient: nil, warning: true),
            Case(name: "search ok, failed gather", searchSucceeded: true,
                 reconcile: .answered(status(complete: false, error: "e")), transient: .refreshFailed, warning: false),
            Case(name: "search ok, no answer", searchSucceeded: true, reconcile: .failed,
                 transient: .refreshFailed, warning: false),
            Case(name: "search failed, complete round", searchSucceeded: false, reconcile: .answered(status()),
                 transient: nil, warning: false),
            Case(name: "search failed, reconcile TCC", searchSucceeded: false,
                 reconcile: .answered(status(complete: false, denied: ["iterm2"])), transient: nil, warning: true),
            Case(name: "search failed, failed gather", searchSucceeded: false,
                 reconcile: .answered(status(complete: false, error: "e")), transient: nil, warning: false),
            Case(name: "search failed, no answer", searchSucceeded: false, reconcile: .failed,
                 transient: nil, warning: false),
        ]
        for c in cases {
            let outcome = RefreshOutcome.decide(searchSucceeded: c.searchSucceeded, reconcile: c.reconcile)
            XCTAssertEqual(outcome, RefreshOutcome(transient: c.transient, raisesAutomationWarning: c.warning), c.name)
        }
    }

    func testIndexProgressGrouping() {
        XCTAssertEqual(MessageLine.indexProgressText(done: 0, total: 0), "Indexing 0 of 0…")
        XCTAssertEqual(MessageLine.indexProgressText(done: 999, total: 1000), "Indexing 999 of 1,000…")
        XCTAssertEqual(MessageLine.indexProgressText(done: 123_456, total: 1_234_567), "Indexing 123,456 of 1,234,567…")
    }

    func testErrorTexts() {
        XCTAssertEqual(MessageLineError.jumpFailed.text, "Jump failed")
        XCTAssertEqual(MessageLineError.resumeFailed.text, "Resume failed")
        XCTAssertEqual(MessageLineError.branchFailed.text, "Branch failed")
        XCTAssertEqual(MessageLineError.searchFailed.text, "Search failed")
        XCTAssertEqual(MessageLineError.indexFailed.text, "Indexing failed")
    }

    // MARK: - Row verb outcomes (§4.5 / §4.6)

    func testInvocationOutcomes() {
        let jump = RowInvocation.jump(target: "iterm2:w0t0p0")
        let resume = RowInvocation.resume(sessionID: "s", cwd: "/Users/example/a")
        let branch = RowInvocation.branch(sessionID: "s", cwd: "/Users/example/a")
        let cases: [(RowInvocation, RowVerbResult, RowInvocationOutcome, Bool)] = [
            (jump, .succeeded, .succeeded(refetchHistory: false), true),
            (jump, .failed, .failed(.jumpFailed), false),
            (jump, .notFound, .targetNotFound, false),
            (jump, .permissionDenied, .permissionDenied, false),
            (resume, .succeeded, .succeeded(refetchHistory: true), true),
            (resume, .failed, .failed(.resumeFailed), false),
            (resume, .notFound, .failed(.resumeFailed), false),
            (resume, .permissionDenied, .permissionDenied, false),
            (branch, .succeeded, .succeeded(refetchHistory: true), true),
            (branch, .failed, .failed(.branchFailed), false),
            (branch, .permissionDenied, .permissionDenied, false),
        ]
        for (invocation, verbResult, outcome, closes) in cases {
            let result = RowInvocationOutcome.classify(invocation, result: verbResult)
            XCTAssertEqual(result, outcome, "\(invocation) \(verbResult)")
            XCTAssertEqual(result.closesPopover, closes, "\(invocation) \(verbResult)")
        }
    }
}
