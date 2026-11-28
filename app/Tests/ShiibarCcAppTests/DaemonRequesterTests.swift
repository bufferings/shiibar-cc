import Darwin
import ShiibarCcCore
import XCTest
@testable import ShiibarCcApp

/// The one request component (DESIGN.md §4.2/§4.5) against a socket the test
/// owns in a temp directory: never the real state dir, and no daemon
/// process.
@MainActor
final class DaemonRequesterTests: XCTestCase {
    private var directory: URL!

    override func setUpWithError() throws {
        // Short names: a Unix socket path must fit in `sun_path`.
        directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("scc-req-\(UUID().uuidString.prefix(8))", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var socketPath: String { directory.appendingPathComponent("d.sock").path }

    private func listen() -> Int32 {
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        XCTAssertGreaterThanOrEqual(fd, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(socketPath.utf8)
        withUnsafeMutableBytes(of: &address.sun_path) { buffer in
            buffer.copyBytes(from: bytes)
            buffer[bytes.count] = 0
        }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        XCTAssertEqual(bound, 0)
        XCTAssertEqual(Darwin.listen(fd, 4), 0)
        return fd
    }

    /// Accepts one connection, reads the request line, writes `chunks` in
    /// order, and closes unless `holdOpen` (then it closes after 3
    /// seconds). The request line goes to `received`.
    private func serveOnce(_ fd: Int32, chunks: [String], holdOpen: Bool = false,
                           received: @escaping @Sendable (String) -> Void = { _ in }) -> XCTestExpectation {
        let served = expectation(description: "served")
        DispatchQueue.global().async {
            let client = accept(fd, nil, nil)
            if client >= 0 {
                var request = Data()
                var buffer = [UInt8](repeating: 0, count: 1024)
                while !request.contains(UInt8(ascii: "\n")) {
                    let count = buffer.withUnsafeMutableBytes { read(client, $0.baseAddress, $0.count) }
                    if count <= 0 { break }
                    request.append(contentsOf: buffer[0..<count])
                }
                received(String(decoding: request, as: UTF8.self))
                for chunk in chunks {
                    let bytes = Array(chunk.utf8)
                    _ = bytes.withUnsafeBytes { write(client, $0.baseAddress, $0.count) }
                }
                if holdOpen { Thread.sleep(forTimeInterval: 3) }
                close(client)
            }
            served.fulfill()
        }
        return served
    }

    func testOneLineReplyAndTheRequestLine() throws {
        let fd = listen()
        defer { close(fd) }
        let lines = LockedBox<String>()
        let served = serveOnce(fd, chunks: [#"{"ok":true,"focus":"focused","message":null}"# + "\n"]) { lines.set($0) }
        let answered = expectation(description: "answered")
        var reply: DaemonReply?
        SocketDaemonRequester(socketPath: socketPath).send(.focus(target: "iterm2:UUID")) {
            reply = $0
            answered.fulfill()
        }
        wait(for: [served, answered], timeout: 5)
        XCTAssertEqual(reply, .reply(#"{"ok":true,"focus":"focused","message":null}"#))
        XCTAssertEqual(lines.get(), #"{"cmd":"focus","target":"iterm2:UUID"}"# + "\n")
    }

    /// A reply longer than one read and split across writes is one line.
    func testALargeReplyArrivesWhole() throws {
        let fd = listen()
        defer { close(fd) }
        let text = String(repeating: "x", count: 300_000)
        let line = #"{"ok":true,"conversation":{"session_id":"s","cwd":null,"title":null,"messages":[{"seq":0,"role":"user","text":"\#(text)"}]}}"#
        let middle = line.index(line.startIndex, offsetBy: 1000)
        let served = serveOnce(fd, chunks: [String(line[..<middle]), String(line[middle...]) + "\n"])
        let answered = expectation(description: "answered")
        var reply: DaemonReply?
        SocketDaemonRequester(socketPath: socketPath).send(.conversationsShow(sessionID: "s")) {
            reply = $0
            answered.fulfill()
        }
        wait(for: [served, answered], timeout: 5)
        XCTAssertEqual(reply, .reply(line))
    }

    func testAnErrorResponseIsAFailure() throws {
        let fd = listen()
        defer { close(fd) }
        let served = serveOnce(fd, chunks: [#"{"ok":false,"error":"invalid request"}"# + "\n"])
        let answered = expectation(description: "answered")
        var reply: DaemonReply?
        SocketDaemonRequester(socketPath: socketPath).send(.doctor) {
            reply = $0
            answered.fulfill()
        }
        wait(for: [served, answered], timeout: 5)
        XCTAssertEqual(reply, .failure(.errorResponse("invalid request")))
    }

    func testNoDaemonIsAConnectFailure() {
        let answered = expectation(description: "answered")
        var reply: DaemonReply?
        SocketDaemonRequester(socketPath: socketPath).send(.seen(target: "t")) {
            reply = $0
            answered.fulfill()
        }
        wait(for: [answered], timeout: 5)
        guard case .failure(.connect)? = reply else { return XCTFail("expected a connect failure, got \(String(describing: reply))") }
    }

    func testAConnectionClosedWithoutAnswerIsAFailure() throws {
        let fd = listen()
        defer { close(fd) }
        let served = serveOnce(fd, chunks: [])
        let answered = expectation(description: "answered")
        var reply: DaemonReply?
        SocketDaemonRequester(socketPath: socketPath).send(.doctor) {
            reply = $0
            answered.fulfill()
        }
        wait(for: [served, answered], timeout: 5)
        XCTAssertEqual(reply, .failure(.closedWithoutReply))
    }

    /// `info` times out after 1.5 seconds (`DaemonRequest.timeoutSeconds`).
    func testARequestTimesOut() throws {
        let fd = listen()
        defer { close(fd) }
        let served = serveOnce(fd, chunks: [], holdOpen: true)
        let answered = expectation(description: "answered")
        var reply: DaemonReply?
        let started = Date()
        SocketDaemonRequester(socketPath: socketPath).send(.info) {
            reply = $0
            answered.fulfill()
        }
        wait(for: [answered], timeout: 5)
        XCTAssertEqual(reply, .failure(.timedOut))
        XCTAssertLessThan(Date().timeIntervalSince(started), 3, "answered before the server closed")
        wait(for: [served], timeout: 5)
    }

    func testAStreamDeliversEveryLineThenCloses() throws {
        let fd = listen()
        defer { close(fd) }
        let served = serveOnce(fd, chunks: [
            #"{"event":"start","total":2,"full_build":true}"# + "\n" + #"{"event":"progress","done":1,"#,
            #""total":2}"# + "\n",
            #"{"event":"done","indexed":2,"removed":0}"# + "\n",
        ])
        let ended = expectation(description: "ended")
        var lines: [String] = []
        var end: DaemonStreamEnd?
        SocketDaemonRequester(socketPath: socketPath).stream(
            .conversationsIndex, label: "test",
            onLine: { lines.append($0) },
            completion: {
                end = $0
                ended.fulfill()
            })
        wait(for: [served, ended], timeout: 5)
        XCTAssertEqual(lines, [
            #"{"event":"start","total":2,"full_build":true}"#,
            #"{"event":"progress","done":1,"total":2}"#,
            #"{"event":"done","indexed":2,"removed":0}"#,
        ])
        XCTAssertEqual(end, .closed)
    }

    func testAStreamEndingInAnErrorResponseIsAFailure() throws {
        let fd = listen()
        defer { close(fd) }
        let served = serveOnce(fd, chunks: [#"{"ok":false,"error":"invalid request"}"# + "\n"])
        let ended = expectation(description: "ended")
        var lines: [String] = []
        var end: DaemonStreamEnd?
        SocketDaemonRequester(socketPath: socketPath).stream(
            .conversationsIndex, label: "test",
            onLine: { lines.append($0) },
            completion: {
                end = $0
                ended.fulfill()
            })
        wait(for: [served, ended], timeout: 5)
        XCTAssertEqual(lines, [])
        XCTAssertEqual(end, .failure(.errorResponse("invalid request")))
    }

    /// A cancelled request calls nothing afterwards (a superseded search).
    func testACancelledRequestCallsNothing() throws {
        let fd = listen()
        defer { close(fd) }
        let served = serveOnce(fd, chunks: [], holdOpen: true)
        var called = false
        let handle = SocketDaemonRequester(socketPath: socketPath).send(.conversationsSearch(query: "")) { _ in
            called = true
        }
        handle.cancel()
        RunLoop.main.run(until: Date().addingTimeInterval(0.5))
        XCTAssertFalse(called)
        wait(for: [served], timeout: 5)
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        XCTAssertFalse(called)
    }

    /// The typed send reads the answer; an answer it cannot read is
    /// `.unreadable`.
    func testTypedSendDecodesOrReportsUnreadable() {
        let stub = StubDaemonRequester()
        var results: [Result<FocusResult, DaemonRequestFailure>] = []
        stub.send(.focus(target: "t"), decode: FocusResult.decode) { results.append($0) }
        stub.send(.focus(target: "t"), decode: FocusResult.decode) { results.append($0) }
        stub.send(.focus(target: "t"), decode: FocusResult.decode) { results.append($0) }
        stub.sent[0].reply(StubReply.focus("not_jumpable"))
        stub.sent[1].reply("garbage")
        stub.sent[2].fail()
        XCTAssertEqual(results.count, 3)
        XCTAssertEqual(try? results[0].get(), .notJumpable)
        guard case .failure(.unreadable) = results[1] else { return XCTFail("expected unreadable") }
        guard case .failure(.connect) = results[2] else { return XCTFail("expected a connect failure") }
    }
}

/// A value shared with the test's server thread.
final class LockedBox<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value?

    func set(_ newValue: Value) {
        lock.lock()
        value = newValue
        lock.unlock()
    }

    func get() -> Value? {
        lock.lock()
        defer { lock.unlock() }
        return value
    }
}
