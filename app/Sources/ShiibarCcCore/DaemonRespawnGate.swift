// Spawning the bundled daemon when a reconnect finds the daemon stopped
// (DESIGN.md §4.5 "daemon lifecycle management", §8.77). Without it, a
// daemon that exits while the app runs (a crash, or `shutdown` from another
// app's Quit on the same state dir) stays absent until the app is relaunched,
// and hook reports go nowhere meanwhile.
//
// "Stopped" is the same test as the version replacement's: the socket file
// is gone, or a connection to it is refused. Any other connect error is not
// a stop, so nothing is spawned next to a daemon that may still be starting.
// The caller runs this at every failed reconnect, so the checks follow the
// reconnect backoff (§9). Two apps spawning at once on the same state dir
// are left to the daemon's double-start prevention (§4.2).

import Foundation

/// Decides, at a failed reconnect, whether to spawn the bundled daemon, and
/// spawns it. Every outward action is injected so the decision is testable
/// without a daemon or a process.
@MainActor
public final class DaemonRespawnGate {
    public struct Environment {
        /// The bundle's `CFBundleShortVersionString`, nil when unknown.
        public var bundleVersion: String?
        /// Whether the bundled `shiibar-ccd` exists.
        public var hasBundledDaemon: () -> Bool
        /// Whether the app is quitting.
        public var isShuttingDown: () -> Bool
        /// Whether a daemon process this app spawned is still running.
        public var isSpawnedDaemonRunning: () -> Bool
        /// Whether the daemon has stopped: the socket file is gone, or a
        /// connection to it is refused (§4.5).
        public var isDaemonStopped: () async -> Bool
        /// Spawns the bundled daemon.
        public var spawnBundledDaemon: () -> Void

        public init(
            bundleVersion: String?,
            hasBundledDaemon: @escaping () -> Bool,
            isShuttingDown: @escaping () -> Bool,
            isSpawnedDaemonRunning: @escaping () -> Bool,
            isDaemonStopped: @escaping () async -> Bool,
            spawnBundledDaemon: @escaping () -> Void
        ) {
            self.bundleVersion = bundleVersion
            self.hasBundledDaemon = hasBundledDaemon
            self.isShuttingDown = isShuttingDown
            self.isSpawnedDaemonRunning = isSpawnedDaemonRunning
            self.isDaemonStopped = isDaemonStopped
            self.spawnBundledDaemon = spawnBundledDaemon
        }
    }

    private let environment: Environment

    public init(environment: Environment) {
        self.environment = environment
    }

    /// Whether a spawn is allowed at all, before looking at the socket: not
    /// while quitting; not without a bundled daemon or a known bundle
    /// version (a manually started daemon is used then — DEVELOPMENT.md);
    /// not while a daemon this app spawned is still running (it may still
    /// be starting, and a second one would only race it).
    private func mayRespawn() -> Bool {
        guard !environment.isShuttingDown() else { return false }
        guard let bundleVersion = environment.bundleVersion,
              !DaemonVersionCheck.normalized(bundleVersion).isEmpty
        else { return false }
        guard environment.hasBundledDaemon() else { return false }
        return !environment.isSpawnedDaemonRunning()
    }

    /// Called after a failed or lost connection, before the next reconnect
    /// is scheduled. Returns whether the bundled daemon was spawned.
    @discardableResult
    public func respawnIfStopped() async -> Bool {
        guard mayRespawn() else { return false }
        guard await environment.isDaemonStopped() else { return false }
        // Re-check after the suspension point: the app may have started
        // quitting, or another failure handler may have spawned meanwhile.
        guard mayRespawn() else { return false }
        environment.spawnBundledDaemon()
        return true
    }
}
