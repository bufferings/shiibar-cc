import XCTest
@testable import ShiibarCcCore

/// The app's requests to the daemon and the decoding of their responses
/// (DESIGN.md §4.2).
final class DaemonRequestTests: XCTestCase {
    private func object(_ request: DaemonRequest) throws -> [String: Any] {
        XCTAssertTrue(request.jsonLine.hasSuffix("\n"), "one line, newline-terminated")
        let data = Data(request.jsonLine.utf8)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    func testRequestLines() throws {
        XCTAssertEqual(DaemonRequest.focus(target: "iterm2:UUID").jsonLine, #"{"cmd":"focus","target":"iterm2:UUID"}"# + "\n")
        XCTAssertEqual(DaemonRequest.seen(target: "process:42").jsonLine, #"{"cmd":"seen","target":"process:42"}"# + "\n")
        XCTAssertEqual(DaemonRequest.doctor.jsonLine, #"{"cmd":"doctor"}"# + "\n")
        XCTAssertEqual(DaemonRequest.reconcile.jsonLine, #"{"cmd":"reconcile"}"# + "\n")
        XCTAssertEqual(DaemonRequest.shutdown.jsonLine, #"{"cmd":"shutdown"}"# + "\n")
        XCTAssertEqual(DaemonRequest.info.jsonLine, #"{"cmd":"info"}"# + "\n")
        XCTAssertEqual(DaemonRequest.conversationsIndex.jsonLine, #"{"cmd":"conversations_index"}"# + "\n")
        XCTAssertEqual(DaemonRequest.conversationsShow(sessionID: "S1").jsonLine,
                       #"{"cmd":"conversations_show","session_id":"S1"}"# + "\n")

        let resume = try object(.openResumeWindow(
            cwd: "/Users/example/demo", sessionID: "S2", terminal: "apple-terminal", fork: true))
        XCTAssertEqual(resume["cmd"] as? String, "open_resume_window")
        XCTAssertEqual(resume["cwd"] as? String, "/Users/example/demo")
        XCTAssertEqual(resume["session_id"] as? String, "S2")
        XCTAssertEqual(resume["terminal"] as? String, "apple-terminal")
        XCTAssertEqual(resume["fork"] as? Bool, true)
        XCTAssertTrue(DaemonRequest.openResumeWindow(cwd: "/a", sessionID: "s", terminal: "iterm2", fork: false)
            .jsonLine.contains(#""fork":false"#))
    }

    func testMarkRequestLines() {
        let cases: [(DaemonRequest, String)] = [
            (.marks, #"{"cmd":"marks"}"#),
            (.mark(.star(sessionID: "S1", position: .bottom)), #"{"cmd":"star","position":"bottom","session_id":"S1"}"#),
            (.mark(.star(sessionID: "S1", position: .top)), #"{"cmd":"star","position":"top","session_id":"S1"}"#),
            (.mark(.star(sessionID: "S1", position: .before("S2"))),
             #"{"cmd":"star","position":{"before":"S2"},"session_id":"S1"}"#),
            (.mark(.unstar(sessionID: "S1")), #"{"cmd":"unstar","session_id":"S1"}"#),
            (.mark(.archive(sessionID: "S1")), #"{"cmd":"archive","session_id":"S1"}"#),
            (.mark(.unarchive(sessionID: "S1")), #"{"cmd":"unarchive","session_id":"S1"}"#),
        ]
        for (request, line) in cases {
            XCTAssertEqual(request.jsonLine, line + "\n", request.command)
        }
        XCTAssertEqual(DaemonRequest.mark(.unstar(sessionID: "S1")).timeoutSeconds, 5)
        XCTAssertNil(DaemonRequest.mark(.star(sessionID: "S1", position: .bottom)).timeoutSeconds,
                     "star waits for the index catch-up")
        XCTAssertNil(DaemonRequest.mark(.archive(sessionID: "S1")).timeoutSeconds)
    }

    func testMarksResponse() {
        let lists = MarksResponse.decode(#"{"ok":true,"starred":["a","b"],"archived":["c"]}"#)
        XCTAssertEqual(lists?.starred, ["a", "b"])
        XCTAssertEqual(lists?.archived, ["c"])
        XCTAssertNil(MarksResponse.decode(#"{"ok":false,"error":"x"}"#))
    }

    /// The query is sent as typed (already NFC), JSON-escaped; an empty
    /// query browses.
    func testSearchRequestCarriesTheQuery() throws {
        XCTAssertEqual(try object(.conversationsSearch(query: ""))["query"] as? String, "")
        let query = "say \"hi\" \u{691C}\u{7D22}"
        XCTAssertEqual(try object(.conversationsSearch(query: query))["query"] as? String, query)
    }

    func testOnlyTheIndexIsAStream() {
        XCTAssertTrue(DaemonRequest.conversationsIndex.isStream)
        XCTAssertFalse(DaemonRequest.conversationsSearch(query: "").isStream)
        XCTAssertFalse(DaemonRequest.focus(target: "t").isStream)
    }

    func testTimeouts() {
        XCTAssertEqual(DaemonRequest.info.timeoutSeconds, 1.5)
        XCTAssertEqual(DaemonRequest.shutdown.timeoutSeconds, 1.5)
        XCTAssertEqual(DaemonRequest.seen(target: "t").timeoutSeconds, 5)
        XCTAssertEqual(DaemonRequest.focus(target: "t").timeoutSeconds, 120)
        XCTAssertEqual(DaemonRequest.openResumeWindow(cwd: "/a", sessionID: "s", terminal: "iterm2", fork: false)
            .timeoutSeconds, 120)
        XCTAssertEqual(DaemonRequest.doctor.timeoutSeconds, 60)
        XCTAssertEqual(DaemonRequest.conversationsShow(sessionID: "s").timeoutSeconds, 30)
        XCTAssertNil(DaemonRequest.reconcile.timeoutSeconds)
        XCTAssertNil(DaemonRequest.conversationsSearch(query: "").timeoutSeconds)
        XCTAssertNil(DaemonRequest.conversationsIndex.timeoutSeconds)
    }

    func testErrorResponse() {
        XCTAssertEqual(DaemonErrorResponse.message(#"{"ok":false,"error":"boom"}"#), "boom")
        XCTAssertNil(DaemonErrorResponse.message(#"{"ok":true}"#))
        XCTAssertNil(DaemonErrorResponse.message(#"{"event":"done","indexed":1,"removed":0}"#))
        XCTAssertNil(DaemonErrorResponse.message("not json"))
    }

    func testFocusResponse() {
        let cases: [(String, FocusResult?)] = [
            (#"{"ok":true,"focus":"focused","message":null}"#, .focused),
            (#"{"ok":true,"focus":"not_found","message":null}"#, .notFound),
            (#"{"ok":true,"focus":"not_jumpable","message":"no tab to jump to"}"#, .notJumpable),
            (#"{"ok":true,"focus":"permission_denied","message":"denied"}"#, .permissionDenied),
            (#"{"ok":true,"focus":"something_new","message":null}"#, nil),
            (#"{"ok":false,"error":"osascript failed"}"#, nil),
            ("not json", nil),
        ]
        for (line, expected) in cases {
            XCTAssertEqual(FocusResult.decode(line), expected, line)
        }
    }

    func testResumeWindowResponse() {
        XCTAssertEqual(ResumeWindowResult.decode(#"{"ok":true,"resume":"opened","message":null}"#), .opened)
        XCTAssertEqual(ResumeWindowResult.decode(#"{"ok":true,"resume":"permission_denied","message":"denied"}"#),
                       .permissionDenied)
        XCTAssertNil(ResumeWindowResult.decode(#"{"ok":false,"error":"--cwd does not exist: '/x'"}"#))
        XCTAssertNil(ResumeWindowResult.decode(""))
    }

    func testAck() {
        XCTAssertTrue(AckResponse.isAck(#"{"ok":true}"#))
        XCTAssertFalse(AckResponse.isAck(#"{"ok":false,"error":"e"}"#))
        XCTAssertFalse(AckResponse.isAck("garbage"))
    }

    /// `not_found` and `not_jumpable` both mean "no tab to move to" for the
    /// row verbs (§4.5); no answer and an unreadable answer are failures.
    func testRowVerbResults() {
        XCTAssertEqual(RowVerbResult(focus: .focused), .succeeded)
        XCTAssertEqual(RowVerbResult(focus: .notFound), .notFound)
        XCTAssertEqual(RowVerbResult(focus: .notJumpable), .notFound)
        XCTAssertEqual(RowVerbResult(focus: .permissionDenied), .permissionDenied)
        XCTAssertEqual(RowVerbResult(focus: nil), .failed)
        XCTAssertEqual(RowVerbResult(resume: .opened), .succeeded)
        XCTAssertEqual(RowVerbResult(resume: .permissionDenied), .permissionDenied)
        XCTAssertEqual(RowVerbResult(resume: nil), .failed)
    }
}
