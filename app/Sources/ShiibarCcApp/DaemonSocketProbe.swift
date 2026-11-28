// Blocking helpers over the daemon's Unix-domain socket for the version
// check at attach time (DESIGN.md §4.5 "daemon lifecycle management"):
// the `info` request (through `SocketDaemonRequester`, like every other
// request), and telling whether the daemon has stopped — the socket file is
// gone, or a connection to it is refused. Also the socket connect that
// `SocketDaemonRequester` uses. Callers run these off the main thread.

import Darwin
import Foundation
import ShiibarCcCore

enum DaemonSocketProbe {
    enum ConnectResult {
        case connected(Int32)
        /// No socket file, or nothing accepts connections on it.
        case stopped
        /// Any other failure, with its `errno`.
        case otherError(Int32)
    }

    /// `timeout` bounds each read and write; nil leaves them unbounded.
    static func connect(socketPath: String, timeout: TimeInterval?) -> ConnectResult {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8)
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard pathBytes.count < capacity else { return .otherError(ENAMETOOLONG) }
        withUnsafeMutableBytes(of: &address.sun_path) { buffer in
            buffer.copyBytes(from: pathBytes)
            buffer[pathBytes.count] = 0
        }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return .otherError(errno) }
        var noSigPipe: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))
        if let timeout {
            var time = timeval(tv_sec: Int(timeout), tv_usec: Int32((timeout - Double(Int(timeout))) * 1_000_000))
            setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &time, socklen_t(MemoryLayout<timeval>.size))
            setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &time, socklen_t(MemoryLayout<timeval>.size))
        }

        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockaddrPointer in
                Darwin.connect(fd, sockaddrPointer, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        if result == 0 { return .connected(fd) }
        let error = errno
        close(fd)
        return (error == ENOENT || error == ECONNREFUSED) ? .stopped : .otherError(error)
    }

    /// The `version` of the daemon's `info` response, nil when no daemon
    /// answered or the response is not a successful `info` response.
    static func fetchVersion(socketPath: String) -> String? {
        guard case .reply(let line)? = SocketDaemonRequester.perform(.info, socketPath: socketPath) else {
            return nil
        }
        return DaemonVersionCheck.parseInfoVersion(Data(line.utf8))
    }

    /// Whether the daemon has stopped (§4.5): the socket file is gone, or a
    /// connection to it is refused. Any other connect error does not count
    /// as stopped, so nothing is spawned next to a daemon that may still be
    /// running.
    static func isStopped(socketPath: String) -> Bool {
        switch connect(socketPath: socketPath, timeout: 0.5) {
        case .connected(let fd):
            close(fd)
            return false
        case .stopped:
            return true
        case .otherError:
            return false
        }
    }
}
