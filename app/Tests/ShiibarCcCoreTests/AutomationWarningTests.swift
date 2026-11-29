// The Automation (TCC) warning row's two causes (DESIGN.md §4.5 "making
// failures visible").

import XCTest
@testable import ShiibarCcCore

final class AutomationWarningTests: XCTestCase {
    private func status(denied: [String]) -> ReconcileStatus {
        ReconcileStatus(complete: denied.isEmpty, permissionDenied: denied, error: nil, finishedAt: 1)
    }

    func testNoWarningAtFirst() {
        XCTAssertFalse(AutomationWarningState().isShown)
    }

    func testTheReconcileCauseFollowsTheLatestStatus() {
        var state = AutomationWarningState()
        state.observeReconcile(status(denied: ["iterm2"]))
        XCTAssertTrue(state.isShown, "a denied terminal shows the row")
        state.observeReconcile(status(denied: []))
        XCTAssertFalse(state.isShown, "an empty list removes the reconcile cause")
    }

    func testNoCompletedRoundIsNoDenial() {
        var state = AutomationWarningState()
        state.observeReconcile(status(denied: ["ghostty"]))
        state.observeReconcile(nil)
        XCTAssertFalse(state.isShown, "a snapshot with no completed round (missing or null) shows no warning")
    }

    func testAVerbDenialStaysAfterTheReconcileCauseClears() {
        var state = AutomationWarningState()
        state.observeReconcile(status(denied: ["iterm2"]))
        state.noteVerbPermissionDenied()
        state.observeReconcile(status(denied: []))
        XCTAssertTrue(state.isShown, "a focus / Resume / Branch denial keeps the one row")
        XCTAssertFalse(state.reconcileDenied)
        XCTAssertTrue(state.verbDenied)
    }
}
