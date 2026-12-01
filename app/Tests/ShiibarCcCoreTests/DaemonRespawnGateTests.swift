import XCTest
@testable import ShiibarCcCore

/// DESIGN.md §4.5 "daemon lifecycle management": a reconnect that finds the
/// daemon stopped spawns the bundled daemon. Spawning and the socket probe
/// are spies; no process is started.
@MainActor
final class DaemonRespawnGateTests: XCTestCase {
    private final class Spy {
        var bundleVersion: String? = "0.9.1"
        var hasBundledDaemon = true
        var isShuttingDown = false
        var spawnedDaemonRunning = false
        /// The probe's answer: socket file gone or connection refused.
        var stopped = true
        /// Runs inside the probe, to change state across the suspension.
        var duringProbe: (() -> Void)?
        var probes = 0
        var spawns = 0

        func environment() -> DaemonRespawnGate.Environment {
            .init(
                bundleVersion: bundleVersion,
                hasBundledDaemon: { self.hasBundledDaemon },
                isShuttingDown: { self.isShuttingDown },
                isSpawnedDaemonRunning: { self.spawnedDaemonRunning },
                isDaemonStopped: {
                    self.probes += 1
                    self.duringProbe?()
                    return self.stopped
                },
                spawnBundledDaemon: {
                    self.spawns += 1
                    // The spawned process runs until the test says otherwise.
                    self.spawnedDaemonRunning = true
                }
            )
        }
    }

    func testDecisionTable() async {
        struct Row {
            let name: String
            var bundleVersion: String? = "0.9.1"
            var hasBundledDaemon = true
            var isShuttingDown = false
            var spawnedDaemonRunning = false
            var stopped = true
            let expectedSpawn: Bool
            let expectedProbe: Bool
        }
        let rows: [Row] = [
            Row(name: "stopped daemon spawns", expectedSpawn: true, expectedProbe: true),
            Row(name: "other connect error does not spawn", stopped: false, expectedSpawn: false, expectedProbe: true),
            Row(name: "quitting does not spawn", isShuttingDown: true, expectedSpawn: false, expectedProbe: false),
            Row(name: "no bundled daemon does not spawn", hasBundledDaemon: false, expectedSpawn: false, expectedProbe: false),
            Row(name: "unknown bundle version does not spawn", bundleVersion: nil, expectedSpawn: false, expectedProbe: false),
            Row(name: "empty bundle version does not spawn", bundleVersion: "", expectedSpawn: false, expectedProbe: false),
            Row(name: "spawned daemon still running does not spawn", spawnedDaemonRunning: true, expectedSpawn: false, expectedProbe: false),
        ]
        for row in rows {
            let spy = Spy()
            spy.bundleVersion = row.bundleVersion
            spy.hasBundledDaemon = row.hasBundledDaemon
            spy.isShuttingDown = row.isShuttingDown
            spy.spawnedDaemonRunning = row.spawnedDaemonRunning
            spy.stopped = row.stopped
            let gate = DaemonRespawnGate(environment: spy.environment())
            let spawned = await gate.respawnIfStopped()
            XCTAssertEqual(spawned, row.expectedSpawn, row.name)
            XCTAssertEqual(spy.spawns, row.expectedSpawn ? 1 : 0, row.name)
            XCTAssertEqual(spy.probes, row.expectedProbe ? 1 : 0, row.name)
        }
    }

    func testQuitStartingDuringTheProbeDoesNotSpawn() async {
        let spy = Spy()
        spy.duringProbe = { spy.isShuttingDown = true }
        let gate = DaemonRespawnGate(environment: spy.environment())
        let spawned = await gate.respawnIfStopped()
        XCTAssertFalse(spawned)
        XCTAssertEqual(spy.spawns, 0)
    }

    func testSpawnDuringTheProbeIsNotDoubled() async {
        let spy = Spy()
        spy.duringProbe = { spy.spawnedDaemonRunning = true }
        let gate = DaemonRespawnGate(environment: spy.environment())
        let spawned = await gate.respawnIfStopped()
        XCTAssertFalse(spawned)
        XCTAssertEqual(spy.spawns, 0)
    }

    func testEachFailedReconnectSpawnsAgainOnceTheSpawnedProcessHasExited() async {
        let spy = Spy()
        let gate = DaemonRespawnGate(environment: spy.environment())
        // First reconnect: stopped, spawn.
        let first = await gate.respawnIfStopped()
        XCTAssertTrue(first)
        // Next reconnect while the spawned daemon is still starting: no spawn.
        let second = await gate.respawnIfStopped()
        XCTAssertFalse(second)
        // The spawned process exited and the socket is still gone: spawn again.
        spy.spawnedDaemonRunning = false
        let third = await gate.respawnIfStopped()
        XCTAssertTrue(third)
        XCTAssertEqual(spy.spawns, 2)
    }

    /// A pending version replacement (the old daemon did not stop within
    /// §9's wait) ends with a spawn by the reconnect path, wired as the
    /// lifecycle manager wires it: a later attach that finds the daemon
    /// stopped spawns nothing more from the version gate.
    func testRespawnEndsAPendingVersionReplacement() async {
        var calls: [String] = []
        var stopped = false
        var spawnedRunning = false
        var now: Double = 0
        var versionGate: DaemonVersionGate!
        versionGate = DaemonVersionGate(environment: .init(
            bundleVersion: "0.9.1",
            hasBundledDaemon: { true },
            fetchDaemonVersion: { "0.9.0" },
            sendShutdown: { calls.append("shutdown") },
            isDaemonStopped: { stopped },
            spawnBundledDaemon: { calls.append("gate spawn") },
            now: { now },
            sleep: { now += $0 }
        ))
        let respawnGate = DaemonRespawnGate(environment: .init(
            bundleVersion: "0.9.1",
            hasBundledDaemon: { true },
            isShuttingDown: { false },
            isSpawnedDaemonRunning: { spawnedRunning },
            isDaemonStopped: { stopped },
            spawnBundledDaemon: {
                calls.append("respawn")
                spawnedRunning = true
                versionGate.endPendingReplacement()
            }
        ))

        let first = await versionGate.checkBeforeAttach(daemonSpawnedByApp: false)
        XCTAssertEqual(first, .oldDaemonStillRunning)
        XCTAssertTrue(versionGate.isReplacementPending)

        // The old daemon stops; the lost connection finds it stopped.
        stopped = true
        let respawned = await respawnGate.respawnIfStopped()
        XCTAssertTrue(respawned)
        XCTAssertFalse(versionGate.isReplacementPending)

        // The spawned process exits and the socket is gone at the next
        // attach: the version gate spawns nothing (the replacement is over).
        spawnedRunning = false
        let later = await versionGate.checkBeforeAttach(daemonSpawnedByApp: false)
        XCTAssertEqual(later, .attach)
        XCTAssertEqual(calls, ["shutdown", "respawn"])
    }
}
