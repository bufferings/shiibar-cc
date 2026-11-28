// DESIGN.md §4.4 / §4.5: parsing the daemon's `doctor` response, the row
// shown without an answer, and the two app-only rows. Fixture JSON strings
// stand in for the daemon (this module does no I/O — SetupCheckView sends
// the request).

import XCTest
@testable import ShiibarCcCore

final class SetupCheckLogicTests: XCTestCase {
    func testParsesOneRowPerCheckPreservingOrderAndFields() {
        let json = """
        {"checks":[
            {"id":"daemon","status":"fail","summary":"daemon not reachable at /tmp/x.sock: connection refused","hint":"the daemon isn't running; open Shiibar CC first"},
            {"id":"hooks","status":"ok","summary":"shiibar-cc@shiibar-cc is enabled in /Users/example/.claude/settings.json","hint":null},
            {"id":"path","status":"warn","summary":"shiibar-cc is not on PATH","hint":"plugin/hooks/report.sh needs it"}
        ]}
        """
        let rows = SetupCheckParsing.parseDoctorJSON(json)
        XCTAssertEqual(rows.map(\.id), ["daemon", "hooks", "path"])
        XCTAssertEqual(rows[0].status, .fail)
        XCTAssertEqual(rows[0].hint, "the daemon isn't running; open Shiibar CC first")
        XCTAssertEqual(rows[1].status, .ok)
        XCTAssertNil(rows[1].hint)
        XCTAssertEqual(rows[2].status, .warn)
        XCTAssertEqual(rows[2].summary, "shiibar-cc is not on PATH")
    }

    func testEmptyChecksArrayParsesToNoRows() {
        XCTAssertEqual(SetupCheckParsing.parseDoctorJSON(#"{"checks":[]}"#), [])
    }

    func testUnrecognizedStatusStringDefaultsToWarnRatherThanFailingToParse() {
        // Forward-compat: a future daemon's new status value must not make
        // the whole row (or the whole window) disappear.
        let json = #"{"checks":[{"id":"future","status":"something-new","summary":"something new","hint":null}]}"#
        let rows = SetupCheckParsing.parseDoctorJSON(json)
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows[0].status, .warn)
    }

    /// §4.4/§4.5: `info` (a terminal that is not running, so its permission
    /// was not checked) shows as ok.
    func testInfoStatusShowsAsOk() {
        let json = #"{"ok":true,"checks":[{"id":"tcc_ghostty","status":"info","summary":"Ghostty is not running; Automation permission not checked","hint":null}]}"#
        let rows = SetupCheckParsing.parseDoctorJSON(json)
        XCTAssertEqual(rows.map(\.status), [.ok])
        XCTAssertEqual(SetupCheckStatus.from(wireValue: "info"), .ok)
    }

    func testParsesTheDaemonsDoctorResponseEnvelope() {
        let json = #"{"ok":true,"checks":[{"id":"daemon","status":"ok","summary":"daemon reachable","hint":null},{"id":"path","status":"warn","summary":"shiibar-cc is not on PATH","hint":"h"}]}"#
        let rows = SetupCheckParsing.parseDoctorJSON(json)
        XCTAssertEqual(rows.map(\.id), ["daemon", "path"])
        XCTAssertEqual(rows.map(\.status), [.ok, .warn])
    }

    func testAnErrorResponseYieldsASingleFailRow() {
        let rows = SetupCheckParsing.parseDoctorJSON(#"{"ok":false,"error":"boom"}"#)
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows[0].status, .fail)
    }

    /// §4.5: without an answer, the Doctor box shows only the failed socket
    /// check.
    func testDaemonUnreachableRowsAreTheFailedSocketCheckAlone() {
        let rows = SetupCheckParsing.daemonUnreachableRows(
            socketPath: "/tmp/example/shiibar-ccd.sock", reason: "no daemon is listening")
        XCTAssertEqual(rows, [
            SetupCheckRow(
                id: "daemon", status: .fail,
                summary: "daemon not reachable at /tmp/example/shiibar-ccd.sock: no daemon is listening",
                hint: "the daemon isn't responding; quit and reopen Shiibar CC"),
        ])
    }

    func testMalformedJSONYieldsASingleFailRowInsteadOfCrashingOrReturningNothing() {
        for malformed in ["", "not json", "{\"checks\":", "{}"] {
            let rows = SetupCheckParsing.parseDoctorJSON(malformed)
            XCTAssertEqual(rows.count, 1, "input: \(malformed)")
            XCTAssertEqual(rows[0].status, .fail, "input: \(malformed)")
        }
    }

    func testStatusSymbols() {
        XCTAssertEqual(SetupCheckStatus.ok.symbol, "✓")
        XCTAssertEqual(SetupCheckStatus.warn.symbol, "⚠")
        XCTAssertEqual(SetupCheckStatus.fail.symbol, "✗")
    }

    // ---- app-side rows (notification permission / Login Item, §4.5) ----

    func testNotificationPermissionRowByState() {
        XCTAssertEqual(
            SetupCheckAppSideRows.notificationPermissionRow(state: .authorized).status,
            .ok
        )
        let denied = SetupCheckAppSideRows.notificationPermissionRow(state: .denied)
        XCTAssertEqual(denied.status, .fail)
        XCTAssertNotNil(denied.hint)
        let notDetermined = SetupCheckAppSideRows.notificationPermissionRow(state: .notDetermined)
        XCTAssertEqual(notDetermined.status, .warn)
        XCTAssertNotNil(notDetermined.hint)
    }

    func testLoginItemRowByEnabledFlag() {
        let enabled = SetupCheckAppSideRows.loginItemRow(enabled: true)
        XCTAssertEqual(enabled.status, .ok)
        XCTAssertNil(enabled.hint)
        let disabled = SetupCheckAppSideRows.loginItemRow(enabled: false)
        XCTAssertEqual(disabled.status, .warn)
        XCTAssertNotNil(disabled.hint)
    }
}
