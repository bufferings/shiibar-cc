// Daemon lifecycle management (DESIGN.md §4.5): on launch,
// try to attach to an already-running daemon; if that fails, spawn the
// bundled `shiibar-ccd` and keep retrying with backoff. On quit, send
// `{"cmd":"shutdown"}` so the daemon exits with the app (§8.8: daemon
// lifecycle is subordinate to the menu bar app, never launchd-resident).
// Before each attach, `DaemonVersionGate` (ShiibarCcCore) replaces a daemon
// whose version differs from the bundle's with the bundled one, sending at
// most one `shutdown` per launch and never to one this app spawned (§4.5,
// §8.66). A replacement whose wait timed out is completed by the gate at a
// later attach that finds the old daemon stopped. After the launch spawn,
// every failed or lost connection asks `DaemonRespawnGate` (ShiibarCcCore)
// whether the daemon has stopped, and if so spawns the bundled daemon
// before the next reconnect (§4.5, §8.77).

import Foundation
import ShiibarCcCore

/// The environment of the spawned daemon: the inherited environment with an
/// augmented PATH.
///
/// An app launched from Finder/Login Items inherits launchd's minimal PATH
/// (`/usr/bin:/bin:/usr/sbin:/sbin`). The daemon's reconcile spawns
/// `claude` via PATH (§4.2 "running reconcile") — and claude's native
/// install location is `~/.local/bin`, which the minimal PATH lacks.
/// Without it every gather fails to run `claude agents`, and reconcile is
/// reduced to a no-op. The daemon's `doctor` also checks this PATH for
/// `shiibar-cc-hook` and `shiibar-cc` (§4.4). Homebrew's bin dirs are
/// appended for good measure; duplicate entries are harmless.
enum SubprocessEnvironment {
    static func withAugmentedPath() -> [String: String] {
        var environment = ProcessInfo.processInfo.environment
        let home = NSHomeDirectory()
        let extras = ["\(home)/.local/bin", "/opt/homebrew/bin", "/usr/local/bin"]
        let current = environment["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin"
        environment["PATH"] = current + ":" + extras.joined(separator: ":")
        return environment
    }
}

@MainActor
final class DaemonLifecycleManager {
    private let socketPath: String
    /// `<state dir>/shiibar-ccd.log` — where an app-spawned daemon's stderr
    /// goes (§4.2). Derived from the same resolved state dir as the socket,
    /// so it honors `SHIIBAR_CC_STATE_DIR` like everything else.
    private let daemonLogPath: String
    private let helpersDirectory: URL?
    /// Sends `shutdown` (the version replacement and Quit).
    private let requester: DaemonRequesting
    private var connection: DaemonConnection?
    private var reconnectAttempt = 0
    private var reconnectWorkItem: DispatchWorkItem?
    private var hasEverConnected = false
    private var daemonProcess: Process?
    private var gate: DaemonVersionGate!
    private var respawnGate: DaemonRespawnGate!
    private var isShuttingDown = false

    /// Called (main actor) whenever the daemon connection's coarse state
    /// changes — drives the "disconnected" warning row + tray dimming
    /// (§4.5).
    var onConnectedChanged: ((Bool) -> Void)?
    /// Called (main actor) for every decoded subscribe event.
    var onEvent: ((SubscribeEvent) -> Void)?

    /// `bundleVersion`: the app bundle's `CFBundleShortVersionString`, nil
    /// when the app runs outside a bundle (§4.5: then no version check).
    init(
        socketPath: String, daemonLogPath: String, helpersDirectory: URL?, bundleVersion: String?,
        requester: DaemonRequesting
    ) {
        self.socketPath = socketPath
        self.daemonLogPath = daemonLogPath
        self.helpersDirectory = helpersDirectory
        self.requester = requester
        let socketPath = socketPath
        gate = DaemonVersionGate(environment: .init(
            bundleVersion: bundleVersion,
            hasBundledDaemon: { [weak self] in self?.bundledDaemonPath() != nil },
            fetchDaemonVersion: {
                await Self.offMain { DaemonSocketProbe.fetchVersion(socketPath: socketPath) }
            },
            sendShutdown: { [requester] in
                await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                    // `shutdown` times out after 1.5 seconds, so this
                    // always resumes (`DaemonRequest.timeoutSeconds`).
                    requester.send(.shutdown) { _ in continuation.resume() }
                }
            },
            isDaemonStopped: {
                await Self.offMain { DaemonSocketProbe.isStopped(socketPath: socketPath) }
            },
            spawnBundledDaemon: { [weak self] in self?.spawnBundledDaemonIfPossible() },
            now: { ProcessInfo.processInfo.systemUptime },
            sleep: { seconds in try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000)) }
        ))
        respawnGate = DaemonRespawnGate(environment: .init(
            bundleVersion: bundleVersion,
            hasBundledDaemon: { [weak self] in self?.bundledDaemonPath() != nil },
            isShuttingDown: { [weak self] in self?.isShuttingDown ?? true },
            isSpawnedDaemonRunning: { [weak self] in self?.daemonProcess?.isRunning == true },
            isDaemonStopped: {
                await Self.offMain { DaemonSocketProbe.isStopped(socketPath: socketPath) }
            },
            spawnBundledDaemon: { [weak self] in
                guard let self else { return }
                self.spawnBundledDaemonIfPossible()
                // This spawn also completes a pending version replacement
                // (§4.5), so the gate does not spawn a second time.
                self.gate.endPendingReplacement()
            }
        ))
    }

    private static func offMain<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(returning: work())
            }
        }
    }

    func start() {
        attemptConnect()
    }

    private func attemptConnect() {
        reconnectWorkItem?.cancel()
        reconnectWorkItem = nil
        // The daemon this app spawned is still running, so the one that
        // answers is ours: never replaced (§4.5).
        let daemonSpawnedByApp = daemonProcess?.isRunning == true
        Task { @MainActor [weak self] in
            guard let self else { return }
            let outcome = await self.gate.checkBeforeAttach(daemonSpawnedByApp: daemonSpawnedByApp)
            guard !self.isShuttingDown else { return }
            switch outcome {
            case .attach, .replaced:
                self.openSubscribeConnection()
            case .oldDaemonStillRunning:
                // §4.5: spawn nothing, stay disconnected (the warning row
                // shows), and keep reconnecting.
                self.onConnectedChanged?(false)
                self.scheduleReconnect()
            }
        }
    }

    private func openSubscribeConnection() {
        let conn = DaemonConnection(socketPath: socketPath)
        connection = conn
        conn.onStateChange = { [weak self] state in
            Task { @MainActor in
                self?.handleStateChange(state)
            }
        }
        conn.onEvent = { [weak self] event in
            Task { @MainActor in
                self?.onEvent?(event)
            }
        }
        conn.connect()
    }

    private func handleStateChange(_ state: DaemonConnectionState) {
        switch state {
        case .ready:
            reconnectAttempt = 0
            hasEverConnected = true
            onConnectedChanged?(true)
        case .failed, .cancelled:
            onConnectedChanged?(false)
            // First-ever failure to attach: nothing is listening yet, so
            // spawn the bundled daemon (dev builds without a helpers
            // directory rely on a manually-started `shiibar-ccd
            // --foreground`, per the M4 task brief). The spawn after a
            // version replacement runs from `DaemonVersionGate` instead,
            // at any attach (§4.5).
            if !hasEverConnected, reconnectAttempt == 0, daemonProcess == nil {
                spawnBundledDaemonIfPossible()
                scheduleReconnect()
                return
            }
            // Any later failure: spawn the bundled daemon when the daemon
            // has stopped (§4.5). Running at each failure, the checks
            // follow the reconnect backoff.
            Task { @MainActor [weak self] in
                guard let self else { return }
                await self.respawnGate.respawnIfStopped()
                self.scheduleReconnect()
            }
        case .connecting:
            break
        }
    }

    private func scheduleReconnect() {
        guard !isShuttingDown else { return }
        let delay = ReconnectBackoff.delay(forAttempt: reconnectAttempt)
        reconnectAttempt += 1
        let workItem = DispatchWorkItem { [weak self] in
            self?.attemptConnect()
        }
        reconnectWorkItem = workItem
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: workItem)
    }

    /// The bundled `shiibar-ccd`, nil when the app has no helpers directory
    /// or the binary is missing (an app run outside a bundle).
    private func bundledDaemonPath() -> String? {
        guard let helpersDirectory else { return nil }
        let path = HelperPathResolver.resolvedPath(for: .shiibarCcd, helpersDirectory: helpersDirectory)
        return FileManager.default.isExecutableFile(atPath: path) ? path : nil
    }

    /// Spawns the bundled daemon: on the first failure to attach, after a
    /// daemon of a different version stopped, and when a reconnect finds
    /// the daemon stopped (§4.5).
    private func spawnBundledDaemonIfPossible() {
        guard let path = bundledDaemonPath() else { return }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = []
        // The augmented PATH (see SubprocessEnvironment): the daemon's
        // reconcile spawns `claude` through PATH (§4.2 "running
        // reconcile"), which launchd's minimal PATH cannot find.
        process.environment = SubprocessEnvironment.withAugmentedPath()
        // §4.2: an app-spawned daemon must not be log-less — redirect its
        // stderr (the daemon's only log stream) to <state dir>/
        // shiibar-ccd.log, overwriting the previous run's file. The state
        // dir may not exist yet on a first run (the daemon itself creates
        // it at bind time, but the log file must exist before the daemon
        // runs), so create it here too. If any of this fails, still spawn —
        // a log-less daemon beats no daemon.
        let logDirectory = (daemonLogPath as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(
            atPath: logDirectory,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        FileManager.default.createFile(atPath: daemonLogPath, contents: nil)
        if let logHandle = FileHandle(forWritingAtPath: daemonLogPath) {
            process.standardError = logHandle
        }
        do {
            try process.run()
            daemonProcess = process
        } catch {
            // Nothing more we can do here beyond keep retrying the
            // connection with backoff; the disconnected warning row
            // surfaces this to the user (§4.5).
        }
    }

    /// Send `{"cmd":"shutdown"}` and tear down (app Quit, §4.5).
    func shutdown(completion: @escaping () -> Void) {
        isShuttingDown = true
        reconnectWorkItem?.cancel()
        // Answered, failed or timed out (1.5 seconds), `completion` runs.
        requester.send(.shutdown) { _ in completion() }
    }
}
