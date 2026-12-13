//! Shared harness for shiibar-ccd integration tests: spin up a real in-process
//! server bound to a temp state dir, and talk to it over real
//! `tokio::net::UnixStream` connections — exactly what `shiibar-cc` and a
//! subscriber do, just without spawning the compiled binaries.
#![allow(dead_code)]

use shiibar_ccd::clock::Clock;
use shiibar_ccd::conversations::live::LivenessProbe;
use shiibar_ccd::conversations::service::ConversationsService;
use shiibar_ccd::conversations::Deps;
use shiibar_ccd::core::Core;
use shiibar_ccd::doctor::{DoctorEnv, SpacesSettingReader};
use shiibar_ccd::gather::GatherResult;
use shiibar_ccd::logging::{Level, Logger};
use shiibar_ccd::paths::StateDir;
use shiibar_ccd::reconcile::{Gatherer, Reconciler, Sleeper};
use shiibar_ccd::server::{self, Services};
use shiibar_ccd::terminal::{AppleScriptOutput, AppleScriptRunner};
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

/// The AppleScript runner of a `TestDaemon`: answers every script with
/// what the test set (`answer`), and records the scripts. Until a test sets
/// an answer, every script fails, so no test depends on a real terminal.
type Answer = Box<dyn Fn(&str) -> AppleScriptOutput + Send + Sync>;

pub struct FakeTerminal {
    answer: Mutex<Answer>,
    pub scripts: Mutex<Vec<String>>,
}

impl FakeTerminal {
    fn new() -> Self {
        Self {
            answer: Mutex::new(Box::new(|_| AppleScriptOutput {
                success: false,
                stdout: String::new(),
                stderr: "no terminal in tests".to_string(),
            })),
            scripts: Mutex::new(Vec::new()),
        }
    }

    pub fn answer(&self, answer: impl Fn(&str) -> AppleScriptOutput + Send + Sync + 'static) {
        *self.answer.lock().unwrap() = Box::new(answer);
    }

    pub fn scripts(&self) -> Vec<String> {
        self.scripts.lock().unwrap().clone()
    }
}

impl AppleScriptRunner for FakeTerminal {
    fn run(&self, script: &str) -> std::io::Result<AppleScriptOutput> {
        self.scripts.lock().unwrap().push(script.to_string());
        Ok((self.answer.lock().unwrap())(script))
    }
}

/// The liveness probe of a `TestDaemon`'s conversations: no process is
/// live unless `live` is set (then every pid file's process is); with
/// `panics` set, every check panics (to exercise how a panic in the
/// conversation processing is contained).
#[derive(Default)]
pub struct FakeProbe {
    pub panics: std::sync::atomic::AtomicBool,
    pub live: std::sync::atomic::AtomicBool,
}

impl LivenessProbe for FakeProbe {
    fn is_live_claude(&self, _pid: i32) -> bool {
        if self.panics.load(std::sync::atomic::Ordering::SeqCst) {
            panic!("liveness probe failed in a test");
        }
        self.live.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Wraps the shared `FakeProbe` so the test keeps a handle to it.
struct SharedProbe(Arc<FakeProbe>);

impl LivenessProbe for SharedProbe {
    fn is_live_claude(&self, pid: i32) -> bool {
        self.0.is_live_claude(pid)
    }
}

/// The Space setting is on (`ok`).
struct SpacesOn;

impl SpacesSettingReader for SpacesOn {
    fn read(&self) -> Option<String> {
        Some("1".to_string())
    }
}

pub struct TestDaemon {
    pub sock_path: PathBuf,
    pub core: Arc<Mutex<Core>>,
    pub reconciler: Arc<Reconciler>,
    pub gatherer: Arc<ScriptedGatherer>,
    pub sleeper: Arc<ManualSleeper>,
    pub terminal: Arc<FakeTerminal>,
    pub probe: Arc<FakeProbe>,
    pub conversations: Arc<ConversationsService>,
    /// Stands in for `~/.claude`: `projects/` (transcripts), `sessions/`
    /// (the pid registry) and `settings.json`.
    pub claude_dir: PathBuf,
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

        let claude_dir = dir.join("claude-home");
        std::fs::create_dir_all(claude_dir.join("projects")).expect("create the projects dir");
        std::fs::create_dir_all(claude_dir.join("sessions")).expect("create the sessions dir");
        let probe = Arc::new(FakeProbe::default());
        let conversations = ConversationsService::new(
            Deps {
                projects_dir: claude_dir.join("projects"),
                sessions_dir: claude_dir.join("sessions"),
                db_path: state_dir.conversations_db(),
                probe: Box::new(SharedProbe(probe.clone())),
                home_dir: Some("/Users/example".to_string()),
            },
            Logger::new(Level::Debug),
        );
        let terminal = Arc::new(FakeTerminal::new());
        let services = Arc::new(Services {
            reconciler: reconciler.clone(),
            terminal: terminal.clone(),
            conversations: conversations.clone(),
            doctor: Arc::new(DoctorEnv {
                socket_path: sock_path.clone(),
                settings_path: claude_dir.join("settings.json"),
                path_env: None,
                spaces_reader: Box::new(SpacesOn),
            }),
            logger: Logger::new(Level::Debug),
        });
        let serve_task = tokio::spawn(server::serve(
            listener,
            core.clone(),
            services,
            shutdown.clone(),
            sock_path.clone(),
        ));
        Self {
            sock_path,
            core,
            reconciler,
            gatherer: scripted,
            sleeper,
            terminal,
            probe,
            conversations,
            claude_dir,
            shutdown,
            serve_task,
        }
    }

    /// Send a request and read every response line until the daemon closes
    /// the connection (the `conversations_index` stream).
    pub async fn request_lines(&self, req: &Request) -> Vec<serde_json::Value> {
        let mut stream = UnixStream::connect(&self.sock_path).await.expect("connect");
        let line = codec::encode_line(req).expect("encode");
        stream.write_all(line.as_bytes()).await.expect("write request");
        let mut reader = BufReader::new(stream);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
                .await
                .expect("timed out waiting for a stream line")
                .expect("read_line failed");
            if n == 0 {
                return lines;
            }
            lines.push(serde_json::from_str(&line).expect("valid JSON line"));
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
        self.subscribe_with(None).await
    }

    /// `subscribe` with the request's `exclude_pid` (§4.2).
    pub async fn subscribe_with(&self, exclude_pid: Option<u32>) -> SubscribeCursor {
        let mut stream = UnixStream::connect(&self.sock_path)
            .await
            .expect("connect for subscribe");
        let line = codec::encode_line(&Request::Subscribe { exclude_pid }).expect("encode subscribe");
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
