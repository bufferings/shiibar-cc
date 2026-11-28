// The one component every app operation uses to talk to shiibar-ccd
// (DESIGN.md §4.2, §4.5): connect to the socket, write one request line,
// read the answer — one line, or the lines of a stream until the daemon
// closes the connection (`conversations_index`). It owns the timeout of
// every request (`DaemonRequest.timeoutSeconds`, ShiibarCcCore) and the
// os_log line of every failure — no daemon, a write that failed, a timeout,
// a connection that ended without an answer, an error response
// (`{"ok":false,...}`), an unreadable answer — so a failed operation is
// never silent (§4.5 "making failures visible"). Callbacks run on the main
// actor, in the order the lines arrived.
//
// The subscribe connection is the separate `DaemonConnection`.

import Darwin
import Foundation
import os
import ShiibarCcCore

/// os_log sink for daemon requests. Subsystem = the bundle id
/// (`cc.shiibar.menubar` in the installed .app; same literal as fallback in
/// dev builds, where Bundle.main has no identifier), category
/// "daemon-request". Inspect with:
///   log show --last 1h --predicate 'subsystem == "cc.shiibar.menubar" AND category == "daemon-request"'
private let requestLog = Logger(
    subsystem: Bundle.main.bundleIdentifier ?? "cc.shiibar.menubar",
    category: "daemon-request"
)

/// Why a request got no usable answer.
enum DaemonRequestFailure: Error, Equatable, CustomStringConvertible {
    /// Nothing accepts connections on the socket (no daemon, or the socket
    /// file is gone), or the connect failed otherwise.
    case connect(String)
    /// The request line could not be written.
    case write(String)
    /// The answer did not arrive within the request's timeout.
    case timedOut
    /// The daemon closed the connection without answering.
    case closedWithoutReply
    /// `{"ok":false,"error":...}`.
    case errorResponse(String)
    /// An answer line this request cannot read.
    case unreadable

    var description: String {
        switch self {
        case .connect(let reason): return reason
        case .write(let reason): return "could not send the request: \(reason)"
        case .timedOut: return "the daemon did not answer in time"
        case .closedWithoutReply: return "the daemon closed the connection without a response"
        case .errorResponse(let message): return "the daemon returned an error: \(message)"
        case .unreadable: return "the daemon's response could not be read"
        }
    }
}

/// The answer to a one-line request.
enum DaemonReply: Equatable {
    /// The response line (never an error response).
    case reply(String)
    case failure(DaemonRequestFailure)
}

/// How a stream ended.
enum DaemonStreamEnd: Equatable {
    /// The daemon closed the connection after its lines.
    case closed
    case failure(DaemonRequestFailure)
}

/// One request in flight. `cancel()` closes its connection; a cancelled
/// request calls none of its callbacks afterwards (a superseded search,
/// a replaced pane load). `@unchecked Sendable`: the mutable state is
/// guarded by `lock`.
final class DaemonRequestHandle: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var socket: Int32 = -1

    init() {}

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let fd = socket
        lock.unlock()
        if fd >= 0 {
            // Wakes a read blocked on the socket; the request thread closes
            // the descriptor.
            Darwin.shutdown(fd, SHUT_RDWR)
        }
    }

    /// Records the connected socket; false when the request was cancelled
    /// before it connected.
    fileprivate func attach(_ fd: Int32) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard !cancelled else { return false }
        socket = fd
        return true
    }

    fileprivate func detach() {
        lock.lock()
        socket = -1
        lock.unlock()
    }
}

/// Sends requests to the daemon. Production: `SocketDaemonRequester`;
/// tests substitute a stub that records the requests and answers them.
@MainActor
protocol DaemonRequesting: AnyObject {
    /// A request answered with one line.
    @discardableResult
    func send(_ request: DaemonRequest, completion: @escaping @MainActor (DaemonReply) -> Void) -> DaemonRequestHandle

    /// A request answered with a stream of lines (`conversations_index`):
    /// `onLine` gets each line, then `completion` how the stream ended.
    /// `label` names the caller in failure log lines (the index on open
    /// and the conversation pane's index send the same request).
    @discardableResult
    func stream(
        _ request: DaemonRequest,
        label: String,
        onLine: @escaping @MainActor (String) -> Void,
        completion: @escaping @MainActor (DaemonStreamEnd) -> Void
    ) -> DaemonRequestHandle
}

extension DaemonRequesting {
    /// A one-line request whose answer `decode` reads; an answer it cannot
    /// read (nil) is logged here and reported as `.unreadable`.
    @discardableResult
    func send<Value>(
        _ request: DaemonRequest,
        decode: @escaping (String) -> Value?,
        completion: @escaping @MainActor (Result<Value, DaemonRequestFailure>) -> Void
    ) -> DaemonRequestHandle {
        send(request) { reply in
            switch reply {
            case .failure(let failure):
                completion(.failure(failure))
            case .reply(let line):
                if let value = decode(line) {
                    completion(.success(value))
                } else {
                    DaemonRequestLogging.log(.unreadable, request: request, line: line)
                    completion(.failure(.unreadable))
                }
            }
        }
    }
}

/// The failure log line, shared by every path that can fail.
enum DaemonRequestLogging {
    static func log(_ failure: DaemonRequestFailure, request: DaemonRequest, label: String? = nil, line: String? = nil) {
        let command = label.map { "\(request.command) (\($0))" } ?? request.command
        let detail = failure.description
        // A missing daemon is the normal answer of the attach-time version
        // check (§4.5 "daemon lifecycle management"): debug, not error.
        if case .connect = failure, request == .info {
            requestLog.debug("\(command, privacy: .public): \(detail, privacy: .public)")
            return
        }
        if let line {
            let excerpt = String(line.prefix(500))
            requestLog.error("\(command, privacy: .public): \(detail, privacy: .public): \(excerpt, privacy: .public)")
        } else {
            requestLog.error("\(command, privacy: .public): \(detail, privacy: .public)")
        }
    }
}

/// The real requester over the daemon's Unix-domain socket. Each request
/// runs on its own connection on a background queue (the daemon answers
/// one request per connection — §4.2).
final class SocketDaemonRequester: DaemonRequesting {
    let socketPath: String

    nonisolated init(socketPath: String) {
        self.socketPath = socketPath
    }

    @discardableResult
    func send(_ request: DaemonRequest, completion: @escaping @MainActor (DaemonReply) -> Void) -> DaemonRequestHandle {
        let handle = DaemonRequestHandle()
        let socketPath = socketPath
        DispatchQueue.global(qos: .userInitiated).async {
            guard let reply = Self.perform(request, socketPath: socketPath, handle: handle) else { return }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard !handle.isCancelled else { return }
                    completion(reply)
                }
            }
        }
        return handle
    }

    @discardableResult
    func stream(
        _ request: DaemonRequest,
        label: String,
        onLine: @escaping @MainActor (String) -> Void,
        completion: @escaping @MainActor (DaemonStreamEnd) -> Void
    ) -> DaemonRequestHandle {
        let handle = DaemonRequestHandle()
        let socketPath = socketPath
        DispatchQueue.global(qos: .userInitiated).async {
            let end = Self.performStream(request, label: label, socketPath: socketPath, handle: handle) { line in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard !handle.isCancelled else { return }
                        onLine(line)
                    }
                }
            }
            guard let end else { return }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard !handle.isCancelled else { return }
                    completion(end)
                }
            }
        }
        return handle
    }

    // MARK: - Blocking I/O (background threads)

    /// One request answered with one line, blocking; logs a failure. nil
    /// when the request was cancelled.
    nonisolated static func perform(
        _ request: DaemonRequest, socketPath: String, handle: DaemonRequestHandle = DaemonRequestHandle()
    ) -> DaemonReply? {
        var first: String?
        let end = exchange(request, socketPath: socketPath, handle: handle) { line in
            first = line
            return false
        }
        switch end {
        case nil:
            return nil
        case .failure(let failure)?:
            DaemonRequestLogging.log(failure, request: request)
            return .failure(failure)
        case .closed?:
            guard let line = first else {
                DaemonRequestLogging.log(.closedWithoutReply, request: request)
                return .failure(.closedWithoutReply)
            }
            if let message = DaemonErrorResponse.message(line) {
                DaemonRequestLogging.log(.errorResponse(message), request: request)
                return .failure(.errorResponse(message))
            }
            return .reply(line)
        }
    }

    /// A stream request, blocking: `onLine` gets each line until the daemon
    /// closes the connection. An error response line ends the stream as a
    /// failure. Logs a failure; nil when the request was cancelled.
    nonisolated static func performStream(
        _ request: DaemonRequest, label: String, socketPath: String, handle: DaemonRequestHandle,
        onLine: @escaping (String) -> Void
    ) -> DaemonStreamEnd? {
        var errorMessage: String?
        let end = exchange(request, socketPath: socketPath, handle: handle) { line in
            if let message = DaemonErrorResponse.message(line) {
                errorMessage = message
                return false
            }
            onLine(line)
            return true
        }
        switch end {
        case nil:
            return nil
        case .failure(let failure)?:
            DaemonRequestLogging.log(failure, request: request, label: label)
            return .failure(failure)
        case .closed?:
            if let errorMessage {
                DaemonRequestLogging.log(.errorResponse(errorMessage), request: request, label: label)
                return .failure(.errorResponse(errorMessage))
            }
            return .closed
        }
    }

    /// Connect, write the request line, and hand each answer line to
    /// `onLine` until it returns false or the daemon closes the
    /// connection (`.closed`). nil when the request was cancelled. The
    /// request's timeout bounds the whole exchange.
    private nonisolated static func exchange(
        _ request: DaemonRequest, socketPath: String, handle: DaemonRequestHandle,
        onLine: (String) -> Bool
    ) -> DaemonStreamEnd? {
        let deadline = request.timeoutSeconds.map { Date().addingTimeInterval($0) }
        let fd: Int32
        switch DaemonSocketProbe.connect(socketPath: socketPath, timeout: request.timeoutSeconds) {
        case .connected(let connected):
            fd = connected
        case .stopped:
            return .failure(.connect("cannot connect to the daemon at \(socketPath): no daemon is listening"))
        case .otherError(let code):
            return .failure(.connect("cannot connect to the daemon at \(socketPath): \(String(cString: strerror(code)))"))
        }
        defer {
            handle.detach()
            close(fd)
        }
        guard handle.attach(fd) else { return nil }

        let bytes = Array(request.jsonLine.utf8)
        var offset = 0
        while offset < bytes.count {
            let written = bytes[offset...].withUnsafeBytes { write(fd, $0.baseAddress, $0.count) }
            if written <= 0 {
                if handle.isCancelled { return nil }
                let code = errno
                if code == EAGAIN || code == EWOULDBLOCK { return .failure(.timedOut) }
                return .failure(.write(String(cString: strerror(code))))
            }
            offset += written
        }

        var pending = Data()
        var chunk = [UInt8](repeating: 0, count: 65536)
        while true {
            if let deadline {
                let remaining = deadline.timeIntervalSinceNow
                guard remaining > 0 else { return .failure(.timedOut) }
                var time = timeval(
                    tv_sec: Int(remaining),
                    tv_usec: Int32((remaining - Double(Int(remaining))) * 1_000_000))
                setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &time, socklen_t(MemoryLayout<timeval>.size))
            }
            let count = chunk.withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
            if handle.isCancelled { return nil }
            if count < 0 {
                let code = errno
                if code == EINTR { continue }
                if code == EAGAIN || code == EWOULDBLOCK { return .failure(.timedOut) }
                return .failure(.closedWithoutReply)
            }
            if count == 0 {
                // A last line without its newline still counts.
                if !pending.isEmpty, let line = String(data: pending, encoding: .utf8), !line.isEmpty {
                    _ = onLine(line)
                }
                return .closed
            }
            pending.append(contentsOf: chunk[0..<count])
            while let newline = pending.firstIndex(of: UInt8(ascii: "\n")) {
                let lineData = pending[pending.startIndex..<newline]
                pending.removeSubrange(pending.startIndex...newline)
                guard let line = String(data: lineData, encoding: .utf8), !line.isEmpty else { continue }
                if !onLine(line) { return .closed }
            }
        }
    }
}
