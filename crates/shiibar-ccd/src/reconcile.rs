//! Running reconcile inside the daemon (DESIGN.md §3.5, §4.2 "running
//! reconcile"): the triggers (startup, periodic, `reconcile` requests), the
//! one-gather-at-a-time rule with coalescing, the startup hold of the
//! `subscribe` snapshot and `list`, and the periodic timer.
//!
//! The gather itself (`claude agents --json`, `ps`, the terminal scans) is
//! `shiibar_cc_client::reconcile::gather`. It runs on a blocking thread so
//! the serial request flow (`Core` behind its mutex) never waits on it;
//! only the application of its result takes the `Core` lock, like any other
//! request.
//!
//! Every outward dependency is injected: the gather's runners
//! (`RunnerGatherer`), the clock (`Clock`) and the timers (`Sleeper`), so
//! tests never run the real `claude`, `ps` or `osascript`, never read the
//! real `~/.claude`, and never wait on real time.

use crate::clock::Clock;
use crate::core::Core;
use crate::logging::Logger;
use crate::{log_error, log_info};
use shiibar_cc_client::reconcile::{
    ClaudeAgentsRunner, GatherResult, RealClaudeAgents, SessionEntrypoints, SessionFileEntrypoints, gather,
};
use shiibar_cc_client::terminal::{AppleScriptRunner, Osascript, PsRunner, RealPs};
use shiibar_cc_proto::ReconcileStatus;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, watch, Notify};

/// §9: how long the startup hold of the snapshot and `list` waits for the
/// startup round before answering with the state as it is.
pub const STARTUP_HOLD_LIMIT: Duration = Duration::from_secs(10);
/// §9: the periodic interval, measured from the end of the previous round.
pub const PERIODIC_INTERVAL_SECS: i64 = 60;
/// §9: how often the periodic timer checks whether the interval has
/// passed. The wall clock keeps running during system sleep while this
/// timer does not, so the first check after waking sees the interval
/// passed and runs a single round.
pub const PERIODIC_CHECK: Duration = Duration::from_secs(5);

/// Produces one round's live list. Called on a blocking thread.
pub trait Gatherer: Send + Sync + 'static {
    fn gather(&self) -> GatherResult;
}

/// The gather over injectable runners (§4.3): production uses the real
/// `claude`, `ps`, `osascript` and `~/.claude/sessions`; tests substitute
/// each of them.
pub struct RunnerGatherer {
    pub claude: Box<dyn ClaudeAgentsRunner + Send + Sync>,
    pub entrypoints: Box<dyn SessionEntrypoints + Send + Sync>,
    pub ps: Box<dyn PsRunner + Send + Sync>,
    pub script: Box<dyn AppleScriptRunner + Send + Sync>,
}

impl RunnerGatherer {
    /// The real runners. `home` is the user's home directory, whose
    /// `.claude/sessions` holds the pid registry (§3.5 step 1).
    pub fn real(home: &Path) -> Self {
        Self {
            claude: Box::new(RealClaudeAgents),
            entrypoints: Box::new(SessionFileEntrypoints {
                sessions_dir: home.join(".claude/sessions"),
            }),
            ps: Box::new(RealPs),
            script: Box::new(Osascript),
        }
    }
}

impl Gatherer for RunnerGatherer {
    fn gather(&self) -> GatherResult {
        gather(
            self.claude.as_ref(),
            self.entrypoints.as_ref(),
            self.ps.as_ref(),
            self.script.as_ref(),
        )
    }
}

/// A one-shot timer. Injected so tests fire timers themselves.
pub trait Sleeper: Send + Sync + 'static {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

/// The real timer.
pub struct TokioSleeper;

impl Sleeper for TokioSleeper {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// What started a round (logged at the round's start, §4.2 "log").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Startup,
    Periodic,
    Request,
}

impl Trigger {
    fn as_str(self) -> &'static str {
        match self {
            Trigger::Startup => "startup",
            Trigger::Periodic => "periodic",
            Trigger::Request => "request",
        }
    }
}

#[derive(Default)]
struct RoundState {
    /// A round (gather + application) is in progress.
    running: bool,
    /// Another round runs right after the current one: every trigger that
    /// arrives while a round runs folds into this single follow-up round.
    pending: Option<Trigger>,
    /// Requests answered when the current round has been applied.
    current_waiters: Vec<oneshot::Sender<ReconcileStatus>>,
    /// Requests answered when the follow-up round has been applied (they
    /// arrived after the current round started).
    next_waiters: Vec<oneshot::Sender<ReconcileStatus>>,
    /// Daemon-clock time at which the last round finished; `None` until
    /// the startup round finishes.
    last_finished_at: Option<i64>,
    /// Periodic checks since the last round finished: the running-time
    /// measure of the interval, which a wall clock set backwards cannot
    /// stall.
    checks_since_finished: u32,
}

/// Runs reconcile rounds for the daemon (§4.2 "running reconcile").
pub struct Reconciler {
    core: Arc<Mutex<Core>>,
    gatherer: Arc<dyn Gatherer>,
    clock: Arc<dyn Clock>,
    logger: Logger,
    state: Mutex<RoundState>,
    /// `true` once the startup hold is released (the startup round was
    /// applied or failed, or the hold limit passed).
    hold_released: watch::Sender<bool>,
}

impl Reconciler {
    pub fn new(core: Arc<Mutex<Core>>, gatherer: Arc<dyn Gatherer>, clock: Arc<dyn Clock>, logger: Logger) -> Arc<Self> {
        let (hold_released, _rx) = watch::channel(false);
        Arc::new(Self {
            core,
            gatherer,
            clock,
            logger,
            state: Mutex::new(RoundState::default()),
            hold_released,
        })
    }

    /// Start the startup round, the hold limit timer and the periodic
    /// timer. Call once, after the socket is bound and state.json restored.
    pub fn start(self: &Arc<Self>, sleeper: Arc<dyn Sleeper>, shutdown: Arc<Notify>) {
        self.trigger(Trigger::Startup, None);

        let this = self.clone();
        let limit_sleeper = sleeper.clone();
        let limit_shutdown = shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = limit_shutdown.notified() => {}
                _ = limit_sleeper.sleep(STARTUP_HOLD_LIMIT) => {
                    if !*this.hold_released.borrow() {
                        log_info!(
                            this.logger,
                            "startup reconcile still running after {}s; answering held snapshot and list with the current state",
                            STARTUP_HOLD_LIMIT.as_secs()
                        );
                        this.release_hold();
                    }
                }
            }
        });

        let this = self.clone();
        tokio::spawn(async move { this.run_periodic(sleeper, shutdown).await });
    }

    /// Wait until the startup hold is released (§4.2): the `subscribe`
    /// snapshot and `list` call this before reading the state.
    pub async fn wait_startup_hold(&self) {
        let mut rx = self.hold_released.subscribe();
        let _ = rx.wait_for(|released| *released).await;
    }

    /// Run a round for a `reconcile` request and wait for the status of
    /// the first round that started after this call (§4.2). `None` only
    /// if the round was dropped without completing.
    pub async fn request(self: &Arc<Self>) -> Option<ReconcileStatus> {
        let (tx, rx) = oneshot::channel();
        self.trigger(Trigger::Request, Some(tx));
        rx.await.ok()
    }

    /// Whether a round is in progress (or about to start). Lets tests check
    /// that a timer tick did or did not start a round.
    pub fn is_round_running(&self) -> bool {
        self.state.lock().expect("reconcile state mutex poisoned").running
    }

    /// The number of `reconcile` requests waiting for a round. Lets tests
    /// know a request has reached the daemon before they let a round end.
    pub fn waiting_request_count(&self) -> usize {
        let state = self.state.lock().expect("reconcile state mutex poisoned");
        state.current_waiters.len() + state.next_waiters.len()
    }

    /// Start a round now, or fold the trigger into the follow-up round when
    /// one is already running (one gather at a time, §4.2).
    fn trigger(self: &Arc<Self>, trigger: Trigger, waiter: Option<oneshot::Sender<ReconcileStatus>>) {
        let mut state = self.state.lock().expect("reconcile state mutex poisoned");
        if state.running {
            state.pending.get_or_insert(trigger);
            state.next_waiters.extend(waiter);
            return;
        }
        state.running = true;
        state.current_waiters.extend(waiter);
        drop(state);
        let this = self.clone();
        tokio::spawn(async move { this.run_rounds(trigger).await });
    }

    /// Run the round for `trigger`, then the follow-up round while one is
    /// pending.
    async fn run_rounds(self: Arc<Self>, mut trigger: Trigger) {
        loop {
            log_info!(self.logger, "reconcile started (trigger={})", trigger.as_str());
            let gatherer = self.gatherer.clone();
            let result = tokio::task::spawn_blocking(move || gatherer.gather())
                .await
                .unwrap_or_else(|e| GatherResult {
                    complete: false,
                    sessions: Vec::new(),
                    permission_denied: Vec::new(),
                    error: Some(format!("the gather did not finish: {e}")),
                });
            let status = self.core.lock().expect("core mutex poisoned").apply_reconcile_round(&result);
            match &status.error {
                Some(error) => log_error!(self.logger, "reconcile gather failed: {error}"),
                None => log_info!(
                    self.logger,
                    "reconcile finished complete={} permission_denied={:?}",
                    status.complete,
                    status.permission_denied
                ),
            }
            // The first round to finish is the startup round; a failed
            // gather releases the hold too (§4.2).
            self.release_hold();

            let mut state = self.state.lock().expect("reconcile state mutex poisoned");
            for waiter in state.current_waiters.drain(..) {
                let _ = waiter.send(status.clone());
            }
            state.last_finished_at = Some(self.clock.now());
            state.checks_since_finished = 0;
            match state.pending.take() {
                Some(next) => {
                    state.current_waiters = std::mem::take(&mut state.next_waiters);
                    trigger = next;
                }
                None => {
                    state.running = false;
                    return;
                }
            }
        }
    }

    fn release_hold(&self) {
        self.hold_released.send_replace(true);
    }

    /// The periodic timer (§4.2, §9): every `PERIODIC_CHECK`, start a round
    /// when no round is running and the interval since the last round
    /// finished has passed, by the wall clock or by the daemon's running
    /// time. Nothing is counted before the startup round finishes, and a
    /// round in progress is never queued behind (the interval runs from its
    /// end).
    async fn run_periodic(self: Arc<Self>, sleeper: Arc<dyn Sleeper>, shutdown: Arc<Notify>) {
        let checks_per_interval = (PERIODIC_INTERVAL_SECS as u64).div_ceil(PERIODIC_CHECK.as_secs()) as u32;
        loop {
            tokio::select! {
                _ = shutdown.notified() => return,
                _ = sleeper.sleep(PERIODIC_CHECK) => {}
            }
            let due = {
                let mut state = self.state.lock().expect("reconcile state mutex poisoned");
                match state.last_finished_at {
                    Some(last) if !state.running => {
                        state.checks_since_finished += 1;
                        self.clock.now() - last >= PERIODIC_INTERVAL_SECS
                            || state.checks_since_finished >= checks_per_interval
                    }
                    _ => false,
                }
            };
            if due {
                self.trigger(Trigger::Periodic, None);
            }
        }
    }
}
