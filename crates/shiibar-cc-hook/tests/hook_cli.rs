//! `shiibar-cc-hook` contract tests over the real executable (§4.1): it
//! always exits 0 with nothing on stdout or stderr (daemon absent, stalled
//! daemon, malformed input, missing or unknown event), and when a daemon is
//! listening, it writes exactly one `hook` request line carrying the hook
//! JSON (without `tool_input` / `tool_response`), the environment variables,
//! and the ancestor walk's pid and tty.
//!
//! The walk's outcome is pinned by the process setup, never by the test
//! runner's own terminal: either the child gets a pseudo-terminal as its
//! controlling terminal (the walk finds it at the hook process itself), or
//! the child runs detached — in a new session with no pty, orphaned so that
//! its only ancestor is the process tree root — so the walk finds nothing.
//!
//! No shiibar-ccd here: a minimal `UnixListener` in a temp state dir is
//! enough to observe what the hook writes.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_shiibar-cc-hook")
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

/// The environment variables the hook collects (§4.1): the terminal ones
/// and `CLAUDE_CODE_ENTRYPOINT`. The child never inherits the developer's
/// own values: the test's outcome must not depend on which terminal it
/// happens to run in, or on whether it runs inside a Claude Code session.
const HOOK_ENV_VARS: [&str; 4] = [
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "ITERM_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
];

/// A pseudo-terminal whose slave becomes the child's controlling terminal,
/// so the hook's ancestor walk (§4.1) finds a terminal at the hook process
/// itself. Without it the outcome would depend on whether the test
/// runner has a controlling terminal (a CI runner has none).
struct Pty {
    master: OwnedFd,
    slave: OwnedFd,
}

impl Pty {
    fn open() -> Self {
        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        // SAFETY: openpty writes two valid fds on success; the name, termios
        // and winsize arguments are optional and passed as null.
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());
        // SAFETY: both fds were just returned by openpty and are owned here.
        unsafe {
            Pty {
                master: OwnedFd::from_raw_fd(master),
                slave: OwnedFd::from_raw_fd(slave),
            }
        }
    }

    /// The slave's `/dev/ttysNNN` path, the form the hook sends as `tty`
    /// (§4.2).
    fn slave_path(&self) -> String {
        // ttyname_r, not ttyname: ttyname's static buffer is shared by the
        // tests running in parallel threads, so one test can read another's
        // half-written path or a null.
        let mut buf = [0 as libc::c_char; 128];
        // SAFETY: buf is a valid writable buffer of the given length.
        let rc = unsafe { libc::ttyname_r(self.slave.as_raw_fd(), buf.as_mut_ptr(), buf.len()) };
        assert_eq!(rc, 0, "ttyname_r failed: {}", std::io::Error::from_raw_os_error(rc));
        // SAFETY: on success ttyname_r wrote a NUL-terminated string into buf.
        unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_str().unwrap().to_string()
    }
}

struct HookRun {
    code: i32,
    elapsed: Duration,
    pid: u32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl HookRun {
    /// The promise of §4.1: exit 0, nothing on stdout or stderr.
    fn assert_silent_success(&self, context: &str) {
        assert_eq!(self.code, 0, "{context}: exit code");
        assert!(self.stdout.is_empty(), "{context}: stdout {:?}", String::from_utf8_lossy(&self.stdout));
        assert!(self.stderr.is_empty(), "{context}: stderr {:?}", String::from_utf8_lossy(&self.stderr));
    }
}

/// Run `shiibar-cc-hook <event>` (no argument when `event` is `None`) with
/// `stdin_bytes` on stdin, the given environment variables (all others of
/// `HOOK_ENV_VARS` removed), and, when `pty` is given, that pty as the
/// child's controlling terminal (a new session acquiring it).
fn run_hook(
    event: Option<&str>,
    stdin_bytes: &[u8],
    state_dir: &std::path::Path,
    env: &[(&str, &str)],
    pty: Option<&Pty>,
) -> HookRun {
    let mut cmd = Command::new(bin());
    cmd.args(event)
        .env("SHIIBAR_CC_STATE_DIR", state_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in HOOK_ENV_VARS {
        cmd.env_remove(name);
    }
    for (name, value) in env {
        cmd.env(name, value);
    }
    if let Some(pty) = pty {
        let slave = pty.slave.as_raw_fd();
        // SAFETY: only async-signal-safe calls (setsid, ioctl) run between
        // fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(slave, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let start = Instant::now();
    let mut child = cmd.spawn().expect("spawn shiibar-cc-hook");
    let pid = child.id();
    // The hook may exit without reading stdin (no or unknown event), so a
    // failed write is not an error here.
    let _ = child.stdin.take().unwrap().write_all(stdin_bytes);
    let output = child.wait_with_output().expect("wait for shiibar-cc-hook");
    HookRun {
        code: output.status.code().unwrap_or(-1),
        elapsed: start.elapsed(),
        pid,
        stdout: output.stdout,
        stderr: output.stderr,
    }
}

/// Run the hook under a controlling terminal with a mock daemon listening,
/// and return the run, everything the child wrote to the socket, and the
/// pty's path.
fn capture_hook(event: &str, fixture: &str, env: &[(&str, &str)]) -> (HookRun, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("shiibar-ccd.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let pty = Pty::open();
    // Read before the run: the tty is revoked when the child, its session
    // leader, exits.
    let tty = pty.slave_path();

    let stdin = std::fs::read(fixture_path(fixture)).unwrap();
    let run = run_hook(Some(event), &stdin, dir.path(), env, Some(&pty));
    run.assert_silent_success(event);

    // The child has exited, so a connection it made is already queued; the
    // deadline only turns a missing connection into a failure, not a hang.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => panic!("the hook never connected to the socket: {e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    let mut written = String::new();
    stream.read_to_string(&mut written).expect("read what the hook wrote");
    drop(pty.master);
    (run, written, tty)
}


fn decode_single_hook(written: &str) -> shiibar_cc_proto::HookRequest {
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 1, "exactly one NDJSON line expected, got {written:?}");
    let request: shiibar_cc_proto::Request =
        shiibar_cc_proto::codec::decode_line(lines[0]).expect("valid Request line");
    let shiibar_cc_proto::Request::Hook(hook) = request else {
        panic!("expected a hook request, got {request:?}");
    };
    hook
}

fn fixture_json(name: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(fixture_path(name)).unwrap()).unwrap()
}

fn env_of(vars: &[(&str, &str)]) -> shiibar_cc_proto::HookEnv {
    shiibar_cc_proto::HookEnv::from_lookup(|name| {
        vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    })
}

/// §4.1/§9: with no daemon listening, the send fails silently and the hook
/// still exits 0 within the send timeout.
#[test]
fn exits_0_silently_when_the_daemon_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    let pty = Pty::open();
    let stdin = std::fs::read(fixture_path("session_start_startup.json")).unwrap();
    let run = run_hook(Some("SessionStart"), &stdin, dir.path(), &[("TERM_PROGRAM", "vscode")], Some(&pty));
    run.assert_silent_success("no daemon");
    assert!(
        run.elapsed < Duration::from_secs(3),
        "should give up around the 1s send timeout, took {:?}",
        run.elapsed
    );
}

/// §4.1/§9: a daemon that accepts nothing and reads nothing cannot hold the
/// hook past the send timeout. The payload is large enough that the write
/// cannot complete into the socket buffer.
#[test]
fn exits_0_silently_within_the_timeout_when_the_daemon_stalls() {
    let dir = tempfile::tempdir().unwrap();
    let _listener = UnixListener::bind(dir.path().join("shiibar-ccd.sock")).unwrap();
    let pty = Pty::open();
    let big_prompt = "x".repeat(4 * 1024 * 1024);
    let stdin = serde_json::to_vec(&serde_json::json!({
        "session_id": "s1",
        "cwd": "/Users/example/src/app",
        "prompt": big_prompt
    }))
    .unwrap();
    let run = run_hook(Some("UserPromptSubmit"), &stdin, dir.path(), &[], Some(&pty));
    run.assert_silent_success("stalled daemon");
    assert!(
        run.elapsed < Duration::from_secs(3),
        "should give up around the 1s send timeout, took {:?}",
        run.elapsed
    );
}

#[test]
fn exits_0_silently_on_malformed_stdin_without_connecting() {
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("shiibar-ccd.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    for stdin in [&b"not json at all"[..], b"", b"{\"session_id\":"] {
        // A fresh pty per run: the tty is revoked when its session leader
        // (the previous child) exits.
        let pty = Pty::open();
        let run = run_hook(Some("SessionStart"), stdin, dir.path(), &[], Some(&pty));
        run.assert_silent_success("malformed stdin");
    }
    assert!(listener.accept().is_err(), "nothing must be sent for stdin that is not JSON");
}

#[test]
fn exits_0_silently_without_an_event_or_with_an_unknown_one() {
    let dir = tempfile::tempdir().unwrap();
    let listener = UnixListener::bind(dir.path().join("shiibar-ccd.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stdin = std::fs::read(fixture_path("session_start_startup.json")).unwrap();
    for event in [None, Some("NotAnEvent"), Some("sessionstart")] {
        let run = run_hook(event, &stdin, dir.path(), &[], None);
        run.assert_silent_success(&format!("event {event:?}"));
    }
    assert!(listener.accept().is_err(), "nothing must be sent without a hooked event");
}

/// §4.2: one `hook` line with the event, the hook JSON, the collected
/// variables only (no other environment), and the walk's pid and tty — the
/// hook process itself owns the pty here.
#[test]
fn delivers_one_hook_request_with_payload_env_pid_and_tty() {
    let env = [
        ("TERM_PROGRAM", "iTerm.app"),
        ("ITERM_SESSION_ID", "w0t0p0:D2DA6A1F-TEST"),
        ("TERM_PROGRAM_VERSION", "3.6.0"),
    ];
    let (run, written, tty) = capture_hook("UserPromptSubmit", "user_prompt_submit.json", &env);
    let hook = decode_single_hook(&written);
    assert_eq!(hook.event, shiibar_cc_proto::HookEvent::UserPromptSubmit);
    assert_eq!(hook.payload, fixture_json("user_prompt_submit.json"));
    assert_eq!(hook.env, env_of(&env));
    assert_eq!(hook.pid, Some(run.pid));
    assert_eq!(hook.tty, Some(tty));
    assert!(hook.ts > 0);
}

/// §4.1: `tool_input` and `tool_response` are removed before sending; the
/// rest of the hook JSON is sent as read.
#[test]
fn post_tool_use_is_sent_without_tool_input_and_tool_response() {
    for fixture in ["post_tool_use.json", "post_tool_use_failure.json"] {
        let (_run, written, _tty) = capture_hook("PostToolUse", fixture, &[]);
        let hook = decode_single_hook(&written);
        let mut expected = fixture_json(fixture);
        let object = expected.as_object_mut().unwrap();
        assert!(object.contains_key("tool_input"), "{fixture}: precondition");
        object.remove("tool_input");
        object.remove("tool_response");
        assert_eq!(hook.payload, expected, "{fixture}");
        assert!(!written.contains("\"tool_input\"") && !written.contains("\"tool_response\""), "{fixture}");
    }
}

/// §4.1: the hook does not classify the terminal; every environment goes to
/// the daemon as collected (an empty variable is left out).
#[test]
fn every_terminal_environment_is_sent_as_collected() {
    for env in [
        &[("TERM_PROGRAM", "Apple_Terminal")][..],
        &[("TERM_PROGRAM", "ghostty"), ("TERM_PROGRAM_VERSION", "1.4.0-main+abc1234")][..],
        &[("TERM_PROGRAM", "vscode"), ("ITERM_SESSION_ID", "w0t0p0:D2DA6A1F-TEST")][..],
        &[("TERM_PROGRAM", ""), ("ITERM_SESSION_ID", "")][..],
        &[][..],
    ] {
        let (run, written, tty) = capture_hook("SessionStart", "session_start_startup.json", env);
        let hook = decode_single_hook(&written);
        assert_eq!(hook.env, env_of(env), "env {env:?}");
        assert_eq!(hook.pid, Some(run.pid), "env {env:?}");
        assert_eq!(hook.tty, Some(tty), "env {env:?}");
    }
}

/// Run `shiibar-cc-hook <event>` with no controlling terminal anywhere up
/// its ancestry, the situation a SessionEnd hook is in after its terminal
/// window was closed: an intermediate `sh`, made a session leader with no
/// controlling terminal, starts the hook in the background and exits, so
/// the hook is orphaned to the process tree root (which has no controlling
/// terminal) before it reads stdin. The hook only walks its ancestry after
/// stdin reaches EOF, so writing stdin after `sh` has exited makes the
/// outcome independent of the test runner's own terminal.
///
/// Returns everything the hook wrote to the mock daemon's socket (empty
/// when it sent nothing).
fn capture_detached_hook(event: &str, fixture: &str, env: &[(&str, &str)]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("shiibar-ccd.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();

    let mut cmd = Command::new("/bin/sh");
    // `<&0` keeps the pipe as the background job's stdin (a non-interactive
    // shell would otherwise give it /dev/null).
    cmd.arg("-c")
        .arg(r#""$0" "$1" <&0 &"#)
        .arg(bin())
        .arg(event)
        .env("SHIIBAR_CC_STATE_DIR", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in HOOK_ENV_VARS {
        cmd.env_remove(name);
    }
    for (name, value) in env {
        cmd.env(name, value);
    }
    // SAFETY: only the async-signal-safe setsid runs between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut shell = cmd.spawn().expect("spawn sh");
    let mut stdin = shell.stdin.take().unwrap();
    let mut stdout = shell.stdout.take().unwrap();
    let status = shell.wait().expect("wait for sh");
    assert!(status.success(), "sh failed: {status:?}");

    // `sh` has exited, so the hook is now orphaned.
    stdin
        .write_all(&std::fs::read(fixture_path(fixture)).unwrap())
        .expect("write stdin");
    drop(stdin);
    // The hook holds the other end of stdout; EOF means it has exited.
    let mut ignored = Vec::new();
    stdout.read_to_end(&mut ignored).expect("wait for the hook to exit");

    match listener.accept() {
        Ok((mut stream, _)) => {
            stream.set_nonblocking(false).unwrap();
            let mut written = String::new();
            stream.read_to_string(&mut written).expect("read what the hook wrote");
            written
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => String::new(),
        Err(e) => panic!("accept failed: {e}"),
    }
}


/// Every terminal environment the daemon's classification distinguishes.
const DETACHED_ENVS: [&[(&str, &str)]; 5] = [
    &[("TERM_PROGRAM", "iTerm.app"), ("ITERM_SESSION_ID", "w0t0p0:D2DA6A1F-TEST")],
    &[("TERM_PROGRAM", "Apple_Terminal")],
    &[("TERM_PROGRAM", "ghostty"), ("TERM_PROGRAM_VERSION", "1.4.0")],
    &[("TERM_PROGRAM", "vscode")],
    &[],
];

/// §4.1: with no controlling terminal anywhere up the ancestry (a closed
/// terminal window, or a session with no terminal at all), every event is
/// still sent, without `pid` and `tty`; the daemon decides (a SessionEnd is
/// applied by session_id, any other event does nothing).
#[test]
fn with_no_controlling_terminal_anywhere_every_event_is_sent_without_pid_and_tty() {
    for (event, fixture) in [
        ("SessionEnd", "session_end.json"),
        ("SessionStart", "session_start_startup.json"),
        ("UserPromptSubmit", "user_prompt_submit.json"),
        ("Stop", "stop_no_background_tasks.json"),
    ] {
        for env in DETACHED_ENVS {
            let written = capture_detached_hook(event, fixture, env);
            let hook = decode_single_hook(&written);
            assert_eq!(serde_json::to_value(hook.event).unwrap(), event, "env {env:?}");
            assert_eq!((hook.pid, hook.tty.as_deref()), (None, None), "{event} env {env:?}");
            assert_eq!(hook.env, env_of(env), "{event} env {env:?}");
            assert_eq!(hook.payload, fixture_json(fixture), "{event} env {env:?}");
            assert!(
                !written.contains("\"pid\"") && !written.contains("\"tty\""),
                "pid and tty must be omitted, got {written:?}"
            );
        }
    }
}

/// Run the hook under a controlling terminal with a mock daemon listening
/// and return everything the child wrote to the socket, or an empty string
/// when it never connected (the child has exited, so a connection it made
/// is already queued).
fn written_under_terminal(event: &str, fixture: &str, env: &[(&str, &str)]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("shiibar-ccd.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let pty = Pty::open();
    let stdin = std::fs::read(fixture_path(fixture)).unwrap();
    let run = run_hook(Some(event), &stdin, dir.path(), env, Some(&pty));
    run.assert_silent_success(&format!("{event} env {env:?}"));
    drop(pty.master);
    match listener.accept() {
        Ok((mut stream, _)) => {
            stream.set_nonblocking(false).unwrap();
            let mut written = String::new();
            stream.read_to_string(&mut written).expect("read what the hook wrote");
            written
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => String::new(),
        Err(e) => panic!("accept failed: {e}"),
    }
}

/// One fixture per event the non-interactive rule is checked on.
const EVENTS_FOR_ENTRYPOINT: [(&str, &str); 5] = [
    ("SessionStart", "session_start_startup.json"),
    ("UserPromptSubmit", "user_prompt_submit.json"),
    ("Stop", "stop_no_background_tasks.json"),
    ("Notification", "notification_idle_prompt.json"),
    ("SessionEnd", "session_end.json"),
];

/// §4.1/§8.67: a session started non-interactively (`claude -p`) carries
/// `CLAUDE_CODE_ENTRYPOINT=sdk-cli` on every event. The hook still sends
/// the request (the daemon decides to ignore it), but without running the
/// ancestor walk, so there is no `pid` or `tty` even under a terminal.
#[test]
fn sdk_cli_entrypoint_is_sent_without_walking_for_every_event() {
    for (event, fixture) in EVENTS_FOR_ENTRYPOINT {
        for env in [
            &[("CLAUDE_CODE_ENTRYPOINT", "sdk-cli")][..],
            &[
                ("CLAUDE_CODE_ENTRYPOINT", "sdk-cli"),
                ("TERM_PROGRAM", "iTerm.app"),
                ("ITERM_SESSION_ID", "w0t0p0:D2DA6A1F-TEST"),
            ][..],
        ] {
            let hook = decode_single_hook(&written_under_terminal(event, fixture, env));
            assert_eq!(hook.env, env_of(env), "{event} env {env:?}");
            assert_eq!((hook.pid, hook.tty.as_deref()), (None, None), "{event} env {env:?}");
        }
    }
}

/// §4.1: a missing, empty or any other `CLAUDE_CODE_ENTRYPOINT` value runs
/// the walk as usual — here the hook process owns the pty.
#[test]
fn other_entrypoint_values_run_the_walk() {
    for (event, fixture) in EVENTS_FOR_ENTRYPOINT {
        for env in [
            &[][..],
            &[("CLAUDE_CODE_ENTRYPOINT", "")][..],
            &[("CLAUDE_CODE_ENTRYPOINT", "cli")][..],
            &[("CLAUDE_CODE_ENTRYPOINT", "claude-vscode")][..],
            &[("CLAUDE_CODE_ENTRYPOINT", "some-future-entrypoint")][..],
        ] {
            let hook = decode_single_hook(&written_under_terminal(event, fixture, env));
            assert_eq!(serde_json::to_value(hook.event).unwrap(), event, "env {env:?}");
            assert!(hook.pid.is_some() && hook.tty.is_some(), "{event} env {env:?}: {hook:?}");
        }
    }
}
