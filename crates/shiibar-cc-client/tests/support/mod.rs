//! Minimal test-only harness: a real in-process shiibar-ccd bound to a temp
//! `SHIIBAR_CC_STATE_DIR`, run on its own OS thread with its own tokio
//! runtime, driven from the (synchronous) test thread over real
//! `std::os::unix::net::UnixStream` connections — i.e. exactly what
//! `shiibar-cc-client`'s blocking client code does. This lets `wait`'s
//! integration tests exercise the real M1 daemon rather than a mock
//! (DESIGN.md / M2 task brief: "the daemon should be the real M1 binary or
//! library, started against a temp SHIIBAR_CC_STATE_DIR, for integration
//! testing").
#![allow(dead_code)]

use shiibar_cc_proto::codec;
use shiibar_ccd::clock::SystemClock;
use shiibar_ccd::core::Core;
use shiibar_ccd::logging::{Level, Logger};
use shiibar_ccd::paths::StateDir;
use shiibar_ccd::conversations::Deps;
use shiibar_ccd::conversations::live::LivenessProbe;
use shiibar_ccd::conversations::service::ConversationsService;
use shiibar_ccd::doctor::{DoctorEnv, SpacesSettingReader};
use shiibar_ccd::reconcile::{Gatherer, Reconciler, Sleeper};
use shiibar_ccd::server::{self, Services};
use shiibar_ccd::terminal::{AppleScriptOutput, AppleScriptRunner};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The daemon's gather in these tests: always a failed gather, so no
/// reconcile round runs `claude`, `ps` or `osascript` or changes an entry.
struct NoGather;

impl Gatherer for NoGather {
    fn gather(&self) -> shiibar_ccd::gather::GatherResult {
        shiibar_ccd::gather::GatherResult {
            complete: false,
            sessions: Vec::new(),
            permission_denied: Vec::new(),
            error: Some("no gather in these tests".to_string()),
        }
    }
}

/// Timers that never fire: no periodic round and no hold limit.
struct NeverSleeper;

impl Sleeper for NeverSleeper {
    fn sleep(&self, _duration: Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
}

/// Fails every script: `wait` never reaches a terminal operation.
struct NoTerminal;

impl AppleScriptRunner for NoTerminal {
    fn run(&self, _script: &str) -> std::io::Result<AppleScriptOutput> {
        Err(std::io::Error::other("no terminal in tests"))
    }
}

/// No process is live.
struct NoLiveness;

impl LivenessProbe for NoLiveness {
    fn is_live_claude(&self, _pid: i32) -> bool {
        false
    }
}

/// No Space setting can be read.
struct NoSpaces;

impl SpacesSettingReader for NoSpaces {
    fn read(&self) -> Option<String> {
        None
    }
}

/// The non-state services, all pointing inside the temp state dir.
fn test_services(state_dir: &StateDir, reconciler: Arc<Reconciler>) -> Services {
    let home = state_dir.root().join("claude-home");
    Services {
        reconciler,
        terminal: Arc::new(NoTerminal),
        conversations: ConversationsService::new(
            Deps {
                projects_dir: home.join("projects"),
                sessions_dir: home.join("sessions"),
                db_path: state_dir.conversations_db(),
                probe: Box::new(NoLiveness),
            },
            Logger::new(Level::Debug),
        ),
        doctor: Arc::new(DoctorEnv {
            socket_path: state_dir.socket(),
            settings_path: home.join("settings.json"),
            path_env: None,
            spaces_reader: Box::new(NoSpaces),
        }),
        logger: Logger::new(Level::Debug),
    }
}

pub struct TestDaemon {
    pub sock_path: PathBuf,
    _dir: tempfile::TempDir,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestDaemon {
    /// Start a real server bound inside a fresh temp dir.
    pub fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let state_dir = StateDir::new(dir.path());
        let sock_path = state_dir.socket();

        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            rt.block_on(async move {
                let listener = server::bind(&state_dir)
                    .await
                    .expect("bind should succeed in a fresh temp dir");
                let (events_tx, _rx) =
                    tokio::sync::broadcast::channel(shiibar_ccd::core::BROADCAST_CAPACITY);
                let mut core = Core::load(
                    &state_dir,
                    Arc::new(SystemClock),
                    Logger::new(Level::Debug),
                    events_tx,
                )
                .expect("Core::load should succeed");
                core.sweep_stale();
                let core = Arc::new(Mutex::new(core));
                let shutdown = Arc::new(tokio::sync::Notify::new());
                let sock = state_dir.socket();
                let reconciler = Reconciler::new(
                    core.clone(),
                    Arc::new(NoGather),
                    Arc::new(SystemClock),
                    Logger::new(Level::Debug),
                );
                reconciler.start(Arc::new(NeverSleeper), shutdown.clone());
                let services = Arc::new(test_services(&state_dir, reconciler));
                server::serve(listener, core, services, shutdown, sock).await;
            });
        });

        // Wait for the socket file to show up (bind happens early in the
        // spawned thread's async block, well before this busy-wait would
        // ever time out in practice).
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !sock_path.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "daemon never created its socket"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        Self {
            sock_path,
            _dir: dir,
            thread: Some(thread),
        }
    }

    /// Send a `hook` request (no response: write one line, then close), as
    /// `shiibar-cc-hook` does.
    pub fn hook(&self, request: shiibar_cc_proto::HookRequest) {
        let mut stream = UnixStream::connect(&self.sock_path).expect("connect for hook");
        let line =
            codec::encode_line(&shiibar_cc_proto::Request::Hook(request)).expect("encode hook");
        stream.write_all(line.as_bytes()).expect("write hook");
    }

    /// Send `{"cmd":"remove","target":...}` and wait for the ack.
    pub fn remove(&self, target: &str) {
        let mut stream = UnixStream::connect(&self.sock_path).expect("connect for remove");
        let req = shiibar_cc_proto::Request::Remove {
            target: target.to_string(),
        };
        let line = codec::encode_line(&req).expect("encode remove");
        stream.write_all(line.as_bytes()).expect("write remove");
        let mut reader = BufReader::new(stream);
        let mut resp = String::new();
        reader.read_line(&mut resp).expect("read remove ack");
    }

    /// Send `{"cmd":"shutdown"}`, wait for the ack, and join the daemon
    /// thread so a subsequent test can safely reuse the port/dir space.
    pub fn shutdown(mut self) {
        if let Ok(mut stream) = UnixStream::connect(&self.sock_path) {
            let line =
                codec::encode_line(&shiibar_cc_proto::Request::Shutdown).expect("encode shutdown");
            let _ = stream.write_all(line.as_bytes());
            let mut reader = BufReader::new(stream);
            let mut resp = String::new();
            let _ = reader.read_line(&mut resp);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A `hook` request (§4.2) from a session running directly in iTerm2 with
/// `$ITERM_SESSION_ID` `w0t0p0:<name>`: the daemon registers it as
/// `iterm2:<name>` (§4.1). Each name gets its own pid, so sessions with
/// different names are never merged by pid (§3.6).
pub fn iterm_hook_request(
    event: shiibar_cc_proto::HookEvent,
    name: &str,
    cwd: &str,
    ts: i64,
) -> shiibar_cc_proto::HookRequest {
    let pid = 10_000 + name.bytes().map(u32::from).sum::<u32>();
    shiibar_cc_proto::HookRequest {
        event,
        payload: serde_json::json!({"session_id": "sess-1", "cwd": cwd}),
        env: shiibar_cc_proto::HookEnv {
            term_program: Some("iTerm.app".to_string()),
            iterm_session_id: Some(format!("w0t0p0:{name}")),
            ..Default::default()
        },
        pid: Some(pid),
        tty: Some("/dev/ttys900".to_string()),
        ts,
    }
}
