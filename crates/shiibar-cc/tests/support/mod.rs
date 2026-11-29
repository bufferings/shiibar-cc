//! Black-box test harness: spawn the real, compiled `shiibar-ccd` binary
//! bound to a temp `SHIIBAR_CC_STATE_DIR`, and drive real `shiibar-cc`
//! subcommands against it as subprocesses — exactly the exit-code contract
//! a user/script observes (DESIGN.md §4.4). `shiibar-ccd` is a dev-dependency
//! of this crate solely so Cargo builds it and exposes
//! `CARGO_BIN_EXE_shiibar-ccd` to these tests.
#![allow(dead_code)]

use shiibar_cc_proto::{Request, codec};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `shiibar-ccd` is a *dependency* crate's binary, not this package's own —
/// unlike `CARGO_BIN_EXE_shiibar-cc` (used below), Cargo does not expose a
/// `CARGO_BIN_EXE_shiibar-ccd` env var for it (that guarantee only covers
/// binaries of the package currently being compiled). Both binaries land
/// in the same build output directory, though, so the sibling path next
/// to our own binary is reliable — except when `shiibar-cc`'s tests are
/// run in isolation before `shiibar-ccd` has ever been built, hence the
/// fallback build below.
fn shiibar_ccd_bin_path() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_BIN_EXE_shiibar-cc"))
        .parent()
        .expect("CARGO_BIN_EXE_shiibar-cc has a parent dir")
        .to_path_buf();
    let bin = dir.join("shiibar-ccd");
    if !bin.exists() {
        let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("crates/shiibar-cc has a workspace root two levels up")
            .to_path_buf();
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "shiibar-ccd", "--bin", "shiibar-ccd"])
            .current_dir(workspace_root)
            .status()
            .expect("failed to invoke cargo to build shiibar-ccd");
        assert!(
            status.success(),
            "cargo build -p shiibar-ccd --bin shiibar-ccd failed"
        );
    }
    bin
}

pub struct TestDaemon {
    pub state_dir: PathBuf,
    pub sock_path: PathBuf,
    child: Child,
}

impl TestDaemon {
    /// Spawn the real `shiibar-ccd --foreground` binary against a fresh temp
    /// dir, and wait until its socket accepts a connection and its startup
    /// reconcile round has finished.
    ///
    /// The daemon runs reconcile itself (DESIGN.md §4.2 "running
    /// reconcile"), so it is started with `PATH` set to an empty directory
    /// and `HOME` to an empty one inside `state_dir`: its gather finds no
    /// `claude` and fails before it would run `ps` or `osascript` or read a
    /// sessions registry, and no round changes an entry.
    pub fn start(state_dir: &Path) -> Self {
        Self::start_with_tools(state_dir, &[])
    }

    /// Like `start`, with these executable shell scripts (name, body) in the
    /// daemon's `PATH`, standing in for `claude`, `ps` and `osascript`.
    pub fn start_with_tools(state_dir: &Path, tools: &[(&str, &str)]) -> Self {
        let bin = state_dir.join("isolated-bin");
        let home = state_dir.join("isolated-home");
        std::fs::create_dir_all(&bin).expect("create the isolated PATH");
        std::fs::create_dir_all(&home).expect("create the isolated HOME");
        for (name, body) in tools {
            use std::os::unix::fs::PermissionsExt as _;
            let path = bin.join(name);
            std::fs::write(&path, body).expect("write a stand-in tool");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod a stand-in tool");
        }
        let child = Command::new(shiibar_ccd_bin_path())
            .arg("--foreground")
            .env("SHIIBAR_CC_STATE_DIR", state_dir)
            .env("SHIIBAR_CC_LOG", "error")
            .env("PATH", &bin)
            .env("HOME", &home)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn shiibar-ccd");

        let sock_path = state_dir.join("shiibar-ccd.sock");
        let deadline = Instant::now() + Duration::from_secs(5);
        // A successful probe connect (dropped immediately — the daemon
        // treats a zero-byte connection as a benign disconnect) proves the
        // daemon is accepting; every later connect in the harness can then
        // expect success.
        // Checking that the socket file merely exists is not enough: the
        // file appears at bind(2), but connects are refused until listen(2)
        // — a real race seen as a CI flake (connect panicking right after
        // startup).
        while UnixStream::connect(&sock_path).is_err() {
            assert!(
                Instant::now() < deadline,
                "shiibar-ccd never accepted a connection on its socket"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let daemon = Self {
            state_dir: state_dir.to_path_buf(),
            sock_path,
            child,
        };
        // `list` is held until the startup round has been applied (§4.2),
        // so after its answer no startup round can race the test's reports.
        daemon.request_line(&Request::List);
        daemon
    }

    /// One request, its response line.
    fn request_line(&self, req: &Request) -> String {
        let mut stream = UnixStream::connect(&self.sock_path).expect("connect");
        let line = codec::encode_line(req).expect("encode request");
        stream.write_all(line.as_bytes()).expect("write request");
        let mut reader = BufReader::new(stream);
        let mut resp = String::new();
        reader.read_line(&mut resp).expect("read response");
        resp
    }

    /// Send a `hook` request directly to the socket (no response), as
    /// `shiibar-cc-hook` does — this harness just needs to put the daemon
    /// into a known state.
    pub fn hook(&self, request: shiibar_cc_proto::HookRequest) {
        let mut stream = UnixStream::connect(&self.sock_path).expect("connect for hook");
        let line = codec::encode_line(&Request::Hook(request)).expect("encode hook");
        stream.write_all(line.as_bytes()).expect("write hook");
    }

    pub fn remove(&self, target: &str) {
        let mut stream = UnixStream::connect(&self.sock_path).expect("connect for remove");
        let req = Request::Remove {
            target: target.to_string(),
        };
        let line = codec::encode_line(&req).expect("encode remove");
        stream.write_all(line.as_bytes()).expect("write remove");
        let mut reader = BufReader::new(stream);
        let mut resp = String::new();
        reader.read_line(&mut resp).expect("read remove ack");
    }

    /// Send a `reconcile` request (§4.2) and wait for its response, so the
    /// daemon has run and applied a round (and broadcast any resulting
    /// events) by the time this returns.
    pub fn reconcile(&self) -> String {
        self.request_line(&Request::Reconcile)
    }

    /// Send `shutdown` (§4.2) and wait for the process to exit.
    pub fn shutdown(&mut self) {
        self.request_line(&Request::Shutdown);
        let _ = self.child.wait();
    }
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The tty the hook requests below report for the session's `claude`
/// process (any absolute tty path works: the daemon only uses it as the
/// `apple-terminal:` / `ghostty:` key, §2).
const HOOK_TTY: &str = "/dev/ttys900";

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
        tty: Some(HOOK_TTY.to_string()),
        ts,
    }
}

/// A `hook` request from a session in a terminal Shiibar CC can't drive,
/// run by the `claude` process `pid`: the daemon registers it as
/// `process:<pid>` (§4.1).
pub fn process_hook_request(
    event: shiibar_cc_proto::HookEvent,
    pid: u32,
    cwd: &str,
    ts: i64,
) -> shiibar_cc_proto::HookRequest {
    shiibar_cc_proto::HookRequest {
        event,
        payload: serde_json::json!({"session_id": "sess-1", "cwd": cwd}),
        env: shiibar_cc_proto::HookEnv::default(),
        pid: Some(pid),
        tty: Some(HOOK_TTY.to_string()),
        ts,
    }
}

pub struct CliOutcome {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Run the real `shiibar-cc` binary with `args`, pointed at `state_dir`.
pub fn shiibar_cc(state_dir: &Path, args: &[&str]) -> CliOutcome {
    let output = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .args(args)
        .env("SHIIBAR_CC_STATE_DIR", state_dir)
        .output()
        .expect("spawn shiibar-cc");
    CliOutcome {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// A running `shiibar-cc subscribe [--json]`, its stdout read line by line on a
/// thread so a test can wait for a line with a deadline instead of blocking
/// forever on a stream that has no end of its own.
pub struct SubscribeCli {
    child: Child,
    lines: std::sync::mpsc::Receiver<String>,
}

impl SubscribeCli {
    /// `shiibar-cc subscribe` (text lines).
    pub fn start(state_dir: &Path) -> Self {
        Self::start_with_args(state_dir, &[])
    }

    /// `shiibar-cc subscribe --json` (JSON lines).
    pub fn start_json(state_dir: &Path) -> Self {
        Self::start_with_args(state_dir, &["--json"])
    }

    fn start_with_args(state_dir: &Path, args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
            .arg("subscribe")
            .args(args)
            .env("SHIIBAR_CC_STATE_DIR", state_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn shiibar-cc subscribe");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    /// The next stdout line, as printed. Panics after 5 seconds without
    /// one.
    pub fn next_text_line(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(5))
            .expect("shiibar-cc subscribe printed no line within 5 seconds")
    }

    /// The next stdout line, parsed as JSON. Panics after 5 seconds without
    /// one.
    pub fn next_line(&self) -> serde_json::Value {
        let line = self.next_text_line();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not a JSON line ({e}): {line}"))
    }

    /// Wait (up to 5 seconds) for the process to exit; its exit code and
    /// stderr.
    pub fn wait_exit(mut self) -> (i32, String) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().expect("poll shiibar-cc subscribe") {
                let mut stderr = String::new();
                if let Some(mut pipe) = self.child.stderr.take() {
                    use std::io::Read as _;
                    let _ = pipe.read_to_string(&mut stderr);
                }
                return (status.code().unwrap_or(-1), stderr);
            }
            assert!(Instant::now() < deadline, "shiibar-cc subscribe did not exit within 5 seconds");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for SubscribeCli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
