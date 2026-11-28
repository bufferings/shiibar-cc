//! Shared harness for shiibar-ccd integration tests: spin up a real in-process
//! server bound to a temp state dir, and talk to it over real
//! `tokio::net::UnixStream` connections — exactly what `shiibar-cc` and a
//! subscriber do, just without spawning the compiled binaries.
#![allow(dead_code)]

use shiibar_cc_client::reconcile::GatherResult;
use shiibar_ccd::clock::Clock;
use shiibar_ccd::core::Core;
use shiibar_ccd::logging::{Level, Logger};
use shiibar_ccd::paths::StateDir;
use shiibar_ccd::reconcile::{Gatherer, Reconciler, Sleeper};
use shiibar_ccd::server;
use shiibar_cc_proto::{
    codec, HookEnv, HookEvent, HookRequest, ReconcileResponse, ReconcileSession, ReconcileStatus, Request,
    SubscribeEvent,
};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// A gather that returns whatever the test set last (`set_next`). Until
/// then it returns an incomplete round with no sessions, which changes no
/// entry: the startup round of a `TestDaemon` leaves the restored state as
/// it is.
pub struct ScriptedGatherer {
    next: Mutex<GatherResult>,
}

impl ScriptedGatherer {
    pub fn new() -> Self {
        Self {
            next: Mutex::new(GatherResult {
                complete: false,
                sessions: Vec::new(),
                permission_denied: Vec::new(),
                error: None,
            }),
        }
    }

    pub fn set_next(&self, result: GatherResult) {
        *self.next.lock().unwrap() = result;
    }
}

impl Gatherer for ScriptedGatherer {
    fn gather(&self) -> GatherResult {
        self.next.lock().unwrap().clone()
    }
}

/// A timer the test fires by hand: every `sleep` stays pending until
/// `fire` is called with its duration, so no test waits on real time.
#[derive(Default)]
pub struct ManualSleeper {
    pending: Mutex<Vec<(Duration, tokio::sync::oneshot::Sender<()>)>>,
    registered: Notify,
}

impl ManualSleeper {
    /// Fire every pending sleep of `duration`; returns how many fired.
    pub fn fire(&self, duration: Duration) -> usize {
        let mut pending = self.pending.lock().unwrap();
        let (fired, kept): (Vec<_>, Vec<_>) = pending.drain(..).partition(|(d, _)| *d == duration);
        *pending = kept;
        let count = fired.len();
        for (_, tx) in fired {
            let _ = tx.send(());
        }
        count
    }

    /// Wait until a sleep of `duration` is pending.
    pub async fn wait_pending(&self, duration: Duration) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.registered.notified();
                if self.pending.lock().unwrap().iter().any(|(d, _)| *d == duration) {
                    return;
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for a pending sleep");
    }
}

impl Sleeper for ManualSleeper {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending.lock().unwrap().push((duration, tx));
        self.registered.notify_waiters();
        Box::pin(async move {
            // A dropped sender (the sleeper is gone) never fires.
            if rx.await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }
}

pub struct TestDaemon {
    pub sock_path: PathBuf,
    pub core: Arc<Mutex<Core>>,
    pub reconciler: Arc<Reconciler>,
    pub gatherer: Arc<ScriptedGatherer>,
    pub sleeper: Arc<ManualSleeper>,
    shutdown: Arc<Notify>,
    serve_task: JoinHandle<()>,
}

impl TestDaemon {
    /// Start a real server bound inside `dir` (a temp `SHIIBAR_CC_STATE_DIR`)
    /// with a scripted gather and hand-fired timers, and return once its
    /// startup reconcile round has been applied.
    pub async fn start(dir: &std::path::Path, clock: Arc<dyn Clock>) -> Self {
        let gatherer = Arc::new(ScriptedGatherer::new());
        let daemon = Self::start_with(dir, clock, gatherer.clone(), gatherer).await;
        daemon.reconciler.wait_startup_hold().await;
        daemon
    }

    /// Start a real server with `gather` behind the reconciler and return
    /// right away, without waiting for the startup round. `scripted` is
    /// what `reconcile` sets results on.
    pub async fn start_with(
        dir: &std::path::Path,
        clock: Arc<dyn Clock>,
        gather: Arc<dyn Gatherer>,
        scripted: Arc<ScriptedGatherer>,
    ) -> Self {
        let state_dir = StateDir::new(dir);
        let listener = server::bind(&state_dir)
            .await
            .expect("bind should succeed in a fresh temp dir");
        let (events_tx, _rx) = tokio::sync::broadcast::channel(shiibar_ccd::core::BROADCAST_CAPACITY);
        let mut core = Core::load(&state_dir, clock.clone(), Logger::new(Level::Debug), events_tx)
            .expect("Core::load should succeed");
        core.sweep_stale(); // startup sweep, mirroring main.rs
        let core = Arc::new(Mutex::new(core));
        let shutdown = Arc::new(Notify::new());
        let sock_path = state_dir.socket();
        let reconciler = Reconciler::new(core.clone(), gather, clock, Logger::new(Level::Debug));
        let sleeper = Arc::new(ManualSleeper::default());
        reconciler.start(sleeper.clone(), shutdown.clone());
        let serve_task = tokio::spawn(server::serve(
            listener,
            core.clone(),
            reconciler.clone(),
            shutdown.clone(),
            sock_path.clone(),
        ));
        Self {
            sock_path,
            core,
            reconciler,
            gatherer: scripted,
            sleeper,
            shutdown,
            serve_task,
        }
    }

    /// Run one reconcile round over the wire (`{"cmd":"reconcile"}`) whose
    /// gather returns this live list, and return the round's status once
    /// the daemon has applied it (and broadcast its events).
    pub async fn reconcile(&self, complete: bool, sessions: Vec<ReconcileSession>) -> ReconcileStatus {
        self.gatherer.set_next(GatherResult {
            complete,
            sessions,
            permission_denied: Vec::new(),
            error: None,
        });
        let resp: ReconcileResponse = self.request(&Request::Reconcile).await.expect("reconcile response");
        assert!(resp.ok);
        resp.reconcile
    }

    /// Send `{"cmd":"shutdown"}`, wait for the ack, and wait for the accept
    /// loop to actually exit (so a second daemon can safely bind the same
    /// socket path right after).
    pub async fn shutdown_and_join(self) {
        let _ack: serde_json::Value = self.request(&Request::Shutdown).await.expect("shutdown ack");
        let _ = tokio::time::timeout(Duration::from_secs(5), self.serve_task).await;
    }

    /// One-shot request/response over a fresh connection (list / info /
    /// remove / seen).
    pub async fn request<T: serde::de::DeserializeOwned>(&self, req: &Request) -> anyhow::Result<T> {
        let mut stream = UnixStream::connect(&self.sock_path).await?;
        let line = codec::encode_line(req)?;
        stream.write_all(line.as_bytes()).await?;
        let mut reader = BufReader::new(stream);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await?;
        Ok(codec::decode_line(&resp_line)?)
    }

    /// Send a `hook` request (no response: write one line, then close), as
    /// `shiibar-cc-hook` does.
    pub async fn hook(&self, request: HookRequest) {
        let mut stream = UnixStream::connect(&self.sock_path)
            .await
            .expect("connect for hook");
        let line = codec::encode_line(&Request::Hook(request)).expect("encode hook");
        stream.write_all(line.as_bytes()).await.expect("write hook");
        // Drop closes the connection (EOF), as the hook does.
    }

    /// Open a `subscribe` connection and return a cursor over its event
    /// stream. Ordering is read directly off the stream (no sleeping).
    pub async fn subscribe(&self) -> SubscribeCursor {
        let mut stream = UnixStream::connect(&self.sock_path)
            .await
            .expect("connect for subscribe");
        let line = codec::encode_line(&Request::Subscribe).expect("encode subscribe");
        stream.write_all(line.as_bytes()).await.expect("write subscribe");
        SubscribeCursor {
            reader: BufReader::new(stream),
        }
    }
}

pub struct SubscribeCursor {
    reader: BufReader<UnixStream>,
}

impl SubscribeCursor {
    /// Read the next agent event (snapshot, `status_changed`,
    /// `agent_removed`), passing over `reconcile_status`, which reports the
    /// round as a whole rather than an agent (tests about it read it with
    /// `next_any_event`).
    pub async fn next_event(&mut self) -> SubscribeEvent {
        loop {
            match self.next_any_event().await {
                SubscribeEvent::ReconcileStatus { .. } => continue,
                event => return event,
            }
        }
    }

    /// Read the next event of any kind, failing the test (via panic) if none
    /// arrives within a generous bound — this is a safety net for a broken
    /// test, not a synchronization mechanism (§ no sleep-based sync).
    pub async fn next_any_event(&mut self) -> SubscribeEvent {
        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(5), self.reader.read_line(&mut line))
            .await
            .expect("timed out waiting for a subscribe event")
            .expect("read_line failed");
        assert!(n > 0, "subscribe stream closed unexpectedly");
        codec::decode_line(&line).expect("valid SubscribeEvent line")
    }
}

/// Read one hand-written hook JSON fixture from the workspace `fixtures/`
/// directory.
pub fn load_fixture(name: &str) -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name);
    let contents = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read fixture {}: {e}", path.display()));
    serde_json::from_str(&contents).unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()))
}

/// The hook environment of a session running directly in iTerm2 with this
/// `$ITERM_SESSION_ID` (§4.1).
pub fn iterm_env(iterm_session_id: &str) -> HookEnv {
    HookEnv {
        term_program: Some("iTerm.app".to_string()),
        iterm_session_id: Some(iterm_session_id.to_string()),
        ..HookEnv::default()
    }
}

/// A `hook` request as `shiibar-cc-hook` sends it (§4.2): the hook JSON
/// `payload`, the environment, and the ancestor walk's `(pid, tty)` (`None`
/// when the walk found no controlling terminal).
pub fn hook_request(
    event: HookEvent,
    payload: serde_json::Value,
    env: HookEnv,
    walk: Option<(u32, &str)>,
    ts: i64,
) -> HookRequest {
    HookRequest {
        event,
        payload,
        env,
        pid: walk.map(|(pid, _)| pid),
        tty: walk.map(|(_, tty)| tty.to_string()),
        ts,
    }
}
