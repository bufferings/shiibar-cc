//! The daemon running reconcile itself (DESIGN.md §4.2 "running
//! reconcile"): the startup hold of the snapshot and `list`, its 10 s
//! limit, the release on a failed gather, one gather at a time with
//! coalescing, when a `reconcile` request is answered, reports applied
//! while a gather runs, the periodic timer, and the reconcile status.
//!
//! The gather is the real `shiibar_cc_client` gather over fake runners
//! (`claude agents`, `ps`, `osascript`, the sessions registry), the clock is
//! a `FakeClock` and the timers are fired by hand: nothing here runs a real
//! command, reads the real `~/.claude` or waits on real time, except the
//! short bounds that check a held answer has not arrived.

mod support;

use shiibar_cc_client::reconcile::{ClaudeAgentsRunner, SessionFileEntrypoints};
use shiibar_cc_client::terminal::{AppleScriptOutput, AppleScriptRunner, PsOutput, PsRunner};
use shiibar_cc_proto::{
    codec, HookEvent, InfoResponse, ListResponse, ReconcileResponse, ReconcileSession, ReconcileStatus,
    ReportPayload, Request, SessionStartSource, Status, SubscribeEvent,
};
use shiibar_ccd::clock::FakeClock;
use shiibar_ccd::reconcile::{RunnerGatherer, PERIODIC_CHECK, STARTUP_HOLD_LIMIT};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{ScriptedGatherer, TestDaemon};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// How long a held answer is checked not to arrive.
const HELD: Duration = Duration::from_millis(200);

const ONE_WAITING_SESSION: &str =
    r#"[{"sessionId":"s-1","cwd":"/Users/example/a","pid":111,"status":"waiting","waitingFor":"permission prompt"}]"#;

// ---- fake runners ----

/// `claude agents --json` that blocks until the test hands it an output,
/// announcing each call first. Once the test drops its `Gate`, every call
/// fails, so no blocked gather outlives a test.
struct GatedClaude {
    started: tokio::sync::mpsc::UnboundedSender<()>,
    outputs: Mutex<std::sync::mpsc::Receiver<std::io::Result<String>>>,
}

impl ClaudeAgentsRunner for GatedClaude {
    fn run(&self) -> std::io::Result<String> {
        let _ = self.started.send(());
        self.outputs
            .lock()
            .unwrap()
            .recv()
            .unwrap_or_else(|_| Err(std::io::Error::other("the test ended")))
    }
}

struct Gate {
    started: tokio::sync::mpsc::UnboundedReceiver<()>,
    outputs: std::sync::mpsc::Sender<std::io::Result<String>>,
}

impl Gate {
    /// Wait until a gather has called `claude agents`.
    async fn next_started(&mut self) {
        tokio::time::timeout(Duration::from_secs(5), self.started.recv())
            .await
            .expect("timed out waiting for a gather to start")
            .expect("gate closed");
    }

    /// Whether no further gather has called `claude agents` yet.
    fn none_started(&mut self) -> bool {
        self.started.try_recv().is_err()
    }

    fn release(&self, output: &str) {
        self.outputs.send(Ok(output.to_string())).unwrap();
    }

    fn release_failure(&self) {
        self.outputs.send(Err(std::io::Error::other("not found"))).unwrap();
    }
}

fn gated_claude() -> (GatedClaude, Gate) {
    let (started_tx, started_rx) = tokio::sync::mpsc::unbounded_channel();
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    (
        GatedClaude { started: started_tx, outputs: Mutex::new(out_rx) },
        Gate { started: started_rx, outputs: out_tx },
    )
}

/// `ps`: pids 111 and 222 each have a tty, so a session no terminal scan
/// matches becomes `process:<pid>`.
struct TtyPs;

impl PsRunner for TtyPs {
    fn run(&self, _pids: &[u32]) -> std::io::Result<PsOutput> {
        Ok(PsOutput { success: true, stdout: "111 ttys004\n222 ttys005\n".to_string() })
    }
}

/// `osascript`: iTerm2 and Terminal.app run with no sessions, Ghostty is
/// not running. With `deny_iterm2`, iTerm2's running query is refused for
/// lack of the Automation permission.
struct Script {
    deny_iterm2: bool,
}

impl AppleScriptRunner for Script {
    fn run(&self, script: &str) -> std::io::Result<AppleScriptOutput> {
        let ok = |stdout: &str| AppleScriptOutput { success: true, stdout: stdout.to_string(), stderr: String::new() };
        if script == shiibar_cc_client::iterm2::build_running_script() {
            if self.deny_iterm2 {
                return Ok(AppleScriptOutput {
                    success: false,
                    stdout: String::new(),
                    stderr: "Not authorized to send Apple events to iTerm2. (-1743)".to_string(),
                });
            }
            return Ok(ok("RUNNING\n"));
        }
        if script == shiibar_cc_client::ghostty::build_version_script() {
            return Ok(ok("NOT_RUNNING\n"));
        }
        Ok(ok("DONE\t0\n"))
    }
}

struct Harness {
    daemon: TestDaemon,
    gate: Gate,
    clock: Arc<FakeClock>,
    _dir: tempfile::TempDir,
}

/// A daemon whose gather runs over the fake runners; returns before the
/// startup round finishes (its gather waits on `gate`).
async fn start(deny_iterm2: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let sessions_dir = dir.path().join("home/.claude/sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let (claude, gate) = gated_claude();
    let gatherer = RunnerGatherer {
        claude: Box::new(claude),
        entrypoints: Box::new(SessionFileEntrypoints { sessions_dir }),
        ps: Box::new(TtyPs),
        script: Box::new(Script { deny_iterm2 }),
    };
    let clock = Arc::new(FakeClock::new(1_000_000));
    let daemon =
        TestDaemon::start_with(&state, clock.clone(), Arc::new(gatherer), Arc::new(ScriptedGatherer::new())).await;
    Harness { daemon, gate, clock, _dir: dir }
}

/// A daemon whose startup round has finished with no sessions.
async fn start_settled() -> Harness {
    let mut h = start(false).await;
    h.gate.next_started().await;
    h.gate.release("[]");
    h.daemon.reconciler.wait_startup_hold().await;
    h
}

async fn request_at<T: serde::de::DeserializeOwned>(sock: PathBuf, req: Request) -> T {
    let mut stream = UnixStream::connect(&sock).await.unwrap();
    stream.write_all(codec::encode_line(&req).unwrap().as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    codec::decode_line(&line).unwrap()
}

fn spawn_request<T: serde::de::DeserializeOwned + Send + 'static>(
    sock: &Path,
    req: Request,
) -> tokio::task::JoinHandle<T> {
    tokio::spawn(request_at(sock.to_path_buf(), req))
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("timed out waiting for a condition");
}

/// A SessionStart report from the session behind `process:222`.
fn session_start_222(now: i64) -> ReportPayload {
    ReportPayload {
        event: HookEvent::SessionStart,
        target: Some("process:222".to_string()),
        session_id: "s-2".to_string(),
        cwd: "/Users/example/b".to_string(),
        transcript_path: None,
        ts: now,
        source: Some(SessionStartSource::Startup),
        notification_type: None,
        message: None,
        prompt: None,
        background_tasks: None,
        last_assistant_message: None,
        pid: Some(222),
    }
}

/// Fire one periodic check and wait until the timer has re-armed (it has
/// decided whether to start a round by then).
async fn tick(h: &Harness) {
    h.daemon.sleeper.wait_pending(PERIODIC_CHECK).await;
    assert_eq!(h.daemon.sleeper.fire(PERIODIC_CHECK), 1);
    h.daemon.sleeper.wait_pending(PERIODIC_CHECK).await;
}

// ---- startup hold ----

#[tokio::test]
async fn startup_holds_the_snapshot_and_list_until_the_startup_round_is_applied() {
    let mut h = start(false).await;
    h.gate.next_started().await;

    let mut sub = h.daemon.subscribe().await;
    let list = spawn_request::<ListResponse>(&h.daemon.sock_path, Request::List);
    assert!(tokio::time::timeout(HELD, sub.next_any_event()).await.is_err(), "the snapshot is held");
    assert!(!list.is_finished(), "list is held");

    // Not held: info, and a report, which is applied while the gather runs.
    let info: InfoResponse = h.daemon.request(&Request::Info).await.unwrap();
    assert!(info.ok);
    h.daemon.report(session_start_222(1_000_000)).await;
    let core = h.daemon.core.clone();
    wait_until(|| core.lock().unwrap().agents.iter().any(|a| a.target == "process:222")).await;

    h.gate.release(
        r#"[{"sessionId":"s-1","cwd":"/Users/example/a","pid":111,"status":"waiting","waitingFor":"permission prompt"},
            {"sessionId":"s-2","cwd":"/Users/example/b","pid":222,"status":"busy"}]"#,
    );

    let SubscribeEvent::Snapshot { agents, reconcile } = sub.next_any_event().await else {
        panic!("expected the snapshot first")
    };
    let waiting = agents.iter().find(|a| a.target == "process:111").expect("the startup round's discovery");
    assert_eq!(waiting.status, Status::Waiting);
    assert!(waiting.unreviewed, "discovered waiting while no app ran: unreviewed in the first snapshot");
    let reported = agents.iter().find(|a| a.target == "process:222").expect("the reported session");
    assert_eq!(reported.last_report_at, 1_000_000, "the report landed before the round");
    assert_eq!(reported.status, Status::Working, "then the round applied claude agents' status");
    assert_eq!(
        reconcile,
        Some(ReconcileStatus { complete: true, permission_denied: vec![], error: None, finished_at: 1_000_000 })
    );

    let list = list.await.unwrap();
    assert_eq!(list.agents.len(), 2);
}

#[tokio::test]
async fn startup_hold_is_released_after_the_limit_and_the_round_still_applies() {
    let mut h = start(false).await;
    h.gate.next_started().await;
    h.daemon.sleeper.wait_pending(STARTUP_HOLD_LIMIT).await;

    let mut sub = h.daemon.subscribe().await;
    assert!(tokio::time::timeout(HELD, sub.next_any_event()).await.is_err(), "held before the limit");

    assert_eq!(h.daemon.sleeper.fire(STARTUP_HOLD_LIMIT), 1);
    let SubscribeEvent::Snapshot { agents, reconcile } = sub.next_any_event().await else {
        panic!("expected the snapshot")
    };
    assert!(agents.is_empty(), "the state as it is when the limit passes");
    assert_eq!(reconcile, None, "no round has completed yet");
    let list: ListResponse = h.daemon.request(&Request::List).await.unwrap();
    assert!(list.agents.is_empty());

    // The round goes on and is applied and broadcast when it completes.
    h.gate.release(ONE_WAITING_SESSION);
    match sub.next_any_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.target, "process:111");
            assert!(agent.unreviewed);
        }
        other => panic!("expected status_changed, got {other:?}"),
    }
    match sub.next_any_event().await {
        SubscribeEvent::ReconcileStatus { reconcile } => assert!(reconcile.complete),
        other => panic!("expected reconcile_status, got {other:?}"),
    }
}

#[tokio::test]
async fn startup_hold_is_released_when_the_gather_fails() {
    let mut h = start(false).await;
    h.gate.next_started().await;
    h.daemon.report(session_start_222(1_000_000)).await;
    let core = h.daemon.core.clone();
    wait_until(|| core.lock().unwrap().agents.iter().any(|a| a.target == "process:222")).await;

    let mut sub = h.daemon.subscribe().await;
    h.gate.release_failure();
    let SubscribeEvent::Snapshot { agents, reconcile } = sub.next_any_event().await else {
        panic!("expected the snapshot")
    };
    assert_eq!(agents.len(), 1, "a failed gather applies nothing");
    let reconcile = reconcile.expect("the failed round is the last completed round");
    assert!(!reconcile.complete);
    assert!(reconcile.permission_denied.is_empty());
    let error = reconcile.error.expect("the failure's reason");
    assert!(error.starts_with("claude agents could not be run"), "{error}");
}

// ---- one gather at a time, and when a request is answered ----

#[tokio::test]
async fn requests_are_answered_by_a_round_that_started_after_them_and_coalesce_into_one_round() {
    let mut h = start_settled().await;
    let sock = h.daemon.sock_path.clone();
    let reconciler = h.daemon.reconciler.clone();

    h.clock.set(2_000);
    let a = spawn_request::<ReconcileResponse>(&sock, Request::Reconcile);
    h.gate.next_started().await;
    wait_until(|| reconciler.waiting_request_count() == 1).await;

    // Two more requests while that round's gather runs.
    let b = spawn_request::<ReconcileResponse>(&sock, Request::Reconcile);
    let c = spawn_request::<ReconcileResponse>(&sock, Request::Reconcile);
    wait_until(|| reconciler.waiting_request_count() == 3).await;

    h.gate.release("[]");
    let a = a.await.unwrap();
    assert_eq!(a.reconcile.finished_at, 2_000);

    // B and C started after round 2: they wait for exactly one more round.
    h.gate.next_started().await;
    assert!(!b.is_finished() && !c.is_finished(), "not answered by the round that was running");
    assert!(h.gate.none_started(), "a single follow-up round");
    h.clock.set(3_000);
    h.gate.release("[]");
    assert_eq!(b.await.unwrap().reconcile.finished_at, 3_000);
    assert_eq!(c.await.unwrap().reconcile.finished_at, 3_000);
    assert!(h.gate.none_started(), "no further round");
    assert!(!reconciler.is_round_running());
}

#[tokio::test]
async fn reports_are_applied_while_a_gather_runs() {
    let mut h = start_settled().await;
    let mut sub = h.daemon.subscribe().await;
    assert!(matches!(sub.next_any_event().await, SubscribeEvent::Snapshot { .. }));

    let pending = spawn_request::<ReconcileResponse>(&h.daemon.sock_path, Request::Reconcile);
    h.gate.next_started().await;
    h.daemon.report(session_start_222(1_000_000)).await;
    match sub.next_any_event().await {
        SubscribeEvent::StatusChanged { agent } => assert_eq!(agent.target, "process:222"),
        other => panic!("expected the report's status_changed during the gather, got {other:?}"),
    }
    assert!(!pending.is_finished());

    h.gate.release(r#"[{"sessionId":"s-2","cwd":"/Users/example/b","pid":222,"status":"busy"}]"#);
    let resp = pending.await.unwrap();
    assert!(resp.ok && resp.reconcile.complete);
}

// ---- the reconcile response ----

#[tokio::test]
async fn a_failed_gather_answers_ok_with_its_error() {
    let mut h = start_settled().await;
    let pending = spawn_request::<ReconcileResponse>(&h.daemon.sock_path, Request::Reconcile);
    h.gate.next_started().await;
    h.gate.release_failure();
    let resp = pending.await.unwrap();
    assert!(resp.ok, "the request was handled");
    assert!(!resp.reconcile.complete);
    assert!(resp.reconcile.error.unwrap().starts_with("claude agents could not be run"));
}

#[tokio::test]
async fn a_denied_terminal_is_reported_by_prefix_and_the_other_sessions_are_applied() {
    let mut h = start(true).await;
    h.gate.next_started().await;
    h.gate.release(ONE_WAITING_SESSION);
    h.daemon.reconciler.wait_startup_hold().await;

    let pending = spawn_request::<ReconcileResponse>(&h.daemon.sock_path, Request::Reconcile);
    h.gate.next_started().await;
    h.gate.release(ONE_WAITING_SESSION);
    let resp = pending.await.unwrap();
    assert_eq!(resp.reconcile.permission_denied, vec!["iterm2"]);
    assert!(!resp.reconcile.complete);
    assert_eq!(resp.reconcile.error, None);
    // The incomplete round sends the unmatched session update-only, so the
    // startup round (also denied) registered nothing under `process:`.
    let list: ListResponse = h.daemon.request(&Request::List).await.unwrap();
    assert!(list.agents.is_empty());
}

// ---- periodic ----

#[tokio::test]
async fn a_periodic_round_runs_once_the_interval_since_the_last_round_has_passed() {
    let mut h = start_settled().await;
    let reconciler = h.daemon.reconciler.clone();

    h.clock.advance(30);
    tick(&h).await;
    assert!(!reconciler.is_round_running(), "30 s after the startup round: not yet");

    h.clock.advance(30);
    tick(&h).await;
    assert!(reconciler.is_round_running(), "60 s after the startup round");
    h.gate.next_started().await;

    // While the round runs, the timer queues nothing behind it.
    h.clock.advance(120);
    tick(&h).await;
    h.gate.release("[]");
    wait_until(|| !reconciler.is_round_running()).await;
    assert!(h.gate.none_started());

    // The interval runs from the end of that round.
    tick(&h).await;
    assert!(!reconciler.is_round_running());
}

#[tokio::test]
async fn rounds_missed_during_system_sleep_run_once_after_waking() {
    let mut h = start_settled().await;
    let reconciler = h.daemon.reconciler.clone();

    // An hour of system sleep: the wall clock moved, the timer did not.
    h.clock.advance(3_600);
    tick(&h).await;
    assert!(reconciler.is_round_running());
    h.gate.next_started().await;
    h.gate.release("[]");
    wait_until(|| !reconciler.is_round_running()).await;

    tick(&h).await;
    assert!(!reconciler.is_round_running(), "the missed rounds are not run one after another");
    assert!(h.gate.none_started());
}

#[tokio::test]
async fn the_interval_also_passes_by_running_time_when_the_wall_clock_goes_back() {
    let mut h = start_settled().await;
    let reconciler = h.daemon.reconciler.clone();

    h.clock.advance(-3_600);
    for _ in 0..11 {
        tick(&h).await;
        assert!(!reconciler.is_round_running());
    }
    tick(&h).await;
    assert!(reconciler.is_round_running(), "twelve 5 s checks make the 60 s interval");
    h.gate.next_started().await;
    h.gate.release("[]");
}

// ---- reconcile status broadcast ----

fn session(target: &str) -> ReconcileSession {
    ReconcileSession {
        target: target.to_string(),
        session_id: format!("sess-{target}"),
        cwd: "/Users/example/c".to_string(),
        status: Status::Working,
        waiting_for: None,
        pid: None,
        update_only: false,
    }
}

#[tokio::test]
async fn reconcile_status_is_broadcast_after_the_rounds_agent_events_and_only_when_the_outcome_changes() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(5_000));
    let daemon = TestDaemon::start(dir.path(), clock.clone()).await;
    let mut sub = daemon.subscribe().await;
    let SubscribeEvent::Snapshot { reconcile, .. } = sub.next_any_event().await else {
        panic!("expected the snapshot")
    };
    assert_eq!(
        reconcile,
        Some(ReconcileStatus { complete: false, permission_denied: vec![], error: None, finished_at: 5_000 }),
        "the snapshot carries the startup round's status"
    );

    // complete changes: the agent event first, then reconcile_status.
    clock.set(5_060);
    daemon.reconcile(true, vec![session("t-a")]).await;
    assert!(matches!(sub.next_any_event().await, SubscribeEvent::StatusChanged { .. }));
    match sub.next_any_event().await {
        SubscribeEvent::ReconcileStatus { reconcile } => {
            assert_eq!(
                reconcile,
                ReconcileStatus { complete: true, permission_denied: vec![], error: None, finished_at: 5_060 }
            );
        }
        other => panic!("expected reconcile_status, got {other:?}"),
    }

    // Same outcome, later finished_at: nothing is broadcast.
    clock.set(5_120);
    let status = daemon.reconcile(true, vec![session("t-a")]).await;
    assert_eq!(status.finished_at, 5_120);

    // A denial changes the outcome.
    daemon.gatherer.set_next(shiibar_cc_client::reconcile::GatherResult {
        complete: false,
        sessions: vec![session("t-a")],
        permission_denied: vec!["apple-terminal".to_string()],
        error: None,
    });
    let resp: ReconcileResponse = daemon.request(&Request::Reconcile).await.unwrap();
    assert_eq!(resp.reconcile.permission_denied, vec!["apple-terminal"]);
    match sub.next_any_event().await {
        SubscribeEvent::ReconcileStatus { reconcile } => {
            assert_eq!(reconcile.permission_denied, vec!["apple-terminal"]);
            assert_eq!(reconcile.finished_at, 5_120);
        }
        other => panic!("expected only the denial's reconcile_status, got {other:?}"),
    }

    let late = daemon.subscribe().await;
    let mut late = late;
    let SubscribeEvent::Snapshot { reconcile, .. } = late.next_any_event().await else {
        panic!("expected the snapshot")
    };
    assert_eq!(reconcile.unwrap().permission_denied, vec!["apple-terminal"]);
}
