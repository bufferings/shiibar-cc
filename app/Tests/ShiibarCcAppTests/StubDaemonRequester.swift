import ShiibarCcCore
@testable import ShiibarCcApp

/// A `DaemonRequesting` that records every request and lets the test answer
/// it: no socket, no daemon. One-line requests land in `sent`, streams in
/// `streams`, in the order they were made.
@MainActor
final class StubDaemonRequester: DaemonRequesting {
    struct Sent {
        let request: DaemonRequest
        let completion: @MainActor (DaemonReply) -> Void
        let handle: DaemonRequestHandle

        /// Answer with a response line.
        @MainActor func reply(_ line: String) { completion(.reply(line)) }
        /// Answer with a failure (no daemon).
        @MainActor func fail() { completion(.failure(.connect("no daemon"))) }
    }

    struct Stream {
        let request: DaemonRequest
        let label: String
        let onLine: @MainActor (String) -> Void
        let completion: @MainActor (DaemonStreamEnd) -> Void
        let handle: DaemonRequestHandle

        /// End the stream: a successful build delivers its `done` line and
        /// closes; a failed one closes without it.
        @MainActor func finish(succeeded: Bool) {
            if succeeded { onLine(#"{"event":"done","indexed":0,"removed":0}"#) }
            completion(.closed)
        }
    }

    var sent: [Sent] = []
    var streams: [Stream] = []
    /// Called after each one-line request is recorded.
    var onSend: (Sent) -> Void = { _ in }
    /// Called after each stream request is recorded.
    var onStream: (Stream) -> Void = { _ in }

    nonisolated init() {}

    @discardableResult
    func send(_ request: DaemonRequest, completion: @escaping @MainActor (DaemonReply) -> Void) -> DaemonRequestHandle {
        let handle = DaemonRequestHandle()
        let entry = Sent(request: request, completion: completion, handle: handle)
        sent.append(entry)
        onSend(entry)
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
        let entry = Stream(request: request, label: label, onLine: onLine, completion: completion, handle: handle)
        streams.append(entry)
        onStream(entry)
        return handle
    }

    // MARK: - Filters

    /// The index on open (`MainSurfaceModel.openIndexLabel`).
    var openIndexes: [Stream] { streams.filter { $0.label == MainSurfaceModel.openIndexLabel } }
    /// The conversation pane's own index runs.
    var paneIndexes: [Stream] { streams.filter { $0.label == MainSurfaceModel.paneIndexLabel } }

    var searches: [Sent] {
        sent.filter { if case .conversationsSearch = $0.request { return true } else { return false } }
    }

    var shows: [Sent] {
        sent.filter { if case .conversationsShow = $0.request { return true } else { return false } }
    }

    /// The row verbs and `seen` (the requests that used to be CLI commands).
    var commands: [Sent] {
        sent.filter {
            switch $0.request {
            case .focus, .openResumeWindow, .seen: return true
            default: return false
            }
        }
    }
}

/// Response lines for the tests.
enum StubReply {
    /// A `conversations_show` answer holding the conversation `detailJSON`.
    static func show(_ detailJSON: String) -> String { #"{"ok":true,"conversation":\#(detailJSON)}"# }
    /// A `conversations_show` answer for a session id not in the index.
    static let notInIndex = #"{"ok":true,"conversation":null}"#
    static func focus(_ result: String) -> String { #"{"ok":true,"focus":"\#(result)","message":null}"# }
    static func resume(_ result: String) -> String { #"{"ok":true,"resume":"\#(result)","message":null}"# }
    static let ack = #"{"ok":true}"#
}
