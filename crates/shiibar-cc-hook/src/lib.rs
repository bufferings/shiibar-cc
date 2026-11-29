//! `shiibar-cc-hook <event>`: the hook-only executable (DESIGN.md §4.1).
//!
//! **Promise**: for any input and any failure — no argument, an unknown
//! event, stdin that is not JSON, no daemon, a connect + write that takes
//! longer than 1 second, a failed ancestor walk, a panic — the process exits
//! 0 and writes nothing to stdout or stderr. A hook must never block or
//! disturb Claude Code (§4.1/§9). `main` catches panics (`guarded`) and
//! silences the panic message, so the release profile must keep unwinding
//! (do not set `panic = "abort"`).
//!
//! The executable only collects what can be read inside the session — the
//! hook JSON on stdin, the event name, the ancestor walk's pid and tty, and
//! four environment variables — and sends them as one `{"cmd":"hook",...}`
//! line (§4.2). Every decision on those values (whether to do anything, the
//! target, the extracted fields) belongs to the daemon.
//!
//! Each outward action (environment lookup, ancestor walk, clock, socket
//! write) is a parameter of `run`, so the tests inject them.

use shiibar_cc_proto::session::{
    ControllingProcess, ProcInfo, controlling_process_from_ancestor_walk,
    is_non_interactive_entrypoint,
};
use shiibar_cc_proto::{HookEnv, HookEvent, HookRequest, Request, codec};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The hooks send timeout (§9): the connect and the write together.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(1);

/// Build the `hook` request from the collected values, or `None` when
/// nothing must be sent: no event argument, an event name outside the seven
/// hooked events, or stdin that is not JSON (the daemon is never sent an
/// invalid value).
///
/// The ancestor walk runs only for a session that is not non-interactive:
/// a `claude -p` hook (`$CLAUDE_CODE_ENTRYPOINT` is `sdk-cli`) is still
/// sent, so the daemon decides to ignore it, but without running the walk
/// (§4.1). A walk that finds no controlling terminal leaves out `pid` and
/// `tty`.
pub fn build_request(
    event_arg: Option<&str>,
    stdin: &[u8],
    env_lookup: impl Fn(&str) -> Option<String>,
    walk: impl FnOnce() -> Option<ControllingProcess>,
    now: i64,
) -> Option<HookRequest> {
    let event = parse_event(event_arg?)?;
    let mut payload: serde_json::Value = serde_json::from_slice(stdin).ok()?;
    HookRequest::omit_unused_payload_fields(&mut payload);
    let env = HookEnv::from_lookup(env_lookup);
    let controlling = if is_non_interactive_entrypoint(env.claude_code_entrypoint.as_deref()) {
        None
    } else {
        walk()
    };
    Some(HookRequest {
        event,
        payload,
        env,
        pid: controlling.as_ref().map(|c| c.pid),
        tty: controlling.map(|c| c.tty),
        ts: now,
    })
}

fn parse_event(name: &str) -> Option<HookEvent> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
}

/// The whole run with its outward actions injected: read stdin (after the
/// event argument has been checked), build the request, hand its encoded
/// line to `send`. Nothing is returned and nothing is printed.
pub fn run(
    event_arg: Option<&str>,
    stdin: impl Read,
    env_lookup: impl Fn(&str) -> Option<String>,
    walk: impl FnOnce() -> Option<ControllingProcess>,
    now: i64,
    send: impl FnOnce(String),
) {
    if event_arg.and_then(parse_event).is_none() {
        return;
    }
    let mut raw = Vec::new();
    let mut stdin = stdin;
    if stdin.read_to_end(&mut raw).is_err() {
        return;
    }
    let Some(request) = build_request(event_arg, &raw, env_lookup, walk, now) else {
        return;
    };
    if let Ok(line) = codec::encode_line(&Request::Hook(request)) {
        send(line);
    }
}

/// Run `f`, swallowing a panic (part of the promise above). The caller is
/// responsible for silencing the panic message (`main` installs an empty
/// panic hook).
pub fn guarded(f: impl FnOnce() + std::panic::UnwindSafe) {
    let _ = std::panic::catch_unwind(f);
}

/// The daemon's socket: `$SHIIBAR_CC_STATE_DIR/shiibar-ccd.sock`, or
/// `~/.local/state/shiibar-cc/shiibar-ccd.sock` when the variable is unset
/// (§2/§9).
pub fn socket_path(env_lookup: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    let state_dir = match env_lookup("SHIIBAR_CC_STATE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => env_lookup("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local/state/shiibar-cc"),
    };
    state_dir.join("shiibar-ccd.sock")
}

/// Write `line` to the daemon's socket, giving up silently once `timeout`
/// has passed (§9). The attempt runs on a side thread that is not joined:
/// waiting on a stalled connect or write would defeat the limit, and the
/// process exits right after this call, tearing the thread down with it.
pub fn send_with_timeout(line: String, socket_path: PathBuf, timeout: Duration) {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().spawn(move || {
        let _ = tx.send(try_send(&line, &socket_path));
    });
    if spawned.is_ok() {
        let _ = rx.recv_timeout(timeout);
    }
}

fn try_send(line: &str, socket_path: &Path) -> std::io::Result<()> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.write_all(line.as_bytes())
}

/// The ancestor walk from this process (§4.1): the first ancestor with a
/// controlling terminal (the hook process and `report.sh`'s shell are
/// detached from it — `??` in `ps`). `shiibar-cc subscribe` runs the same
/// walk for its `exclude_pid` (§4.4).
pub fn resolve_controlling_process() -> Option<ControllingProcess> {
    controlling_process_from_ancestor_walk(std::process::id() as i32, proc_info)
}

/// One process's parent pid + controlling tty via
/// `proc_pidinfo(PROC_PIDTBSDINFO)` (libproc): a single in-process syscall
/// per hop that yields both values, so the walk stays inside the 1-second
/// budget with no `ps` subprocess. Returns `None` if the pid can't be
/// inspected (exited, or not permitted).
fn proc_info(pid: i32) -> Option<ProcInfo> {
    // SAFETY: `proc_pidinfo` fills a caller-owned, correctly sized
    // `proc_bsdinfo`; we check its return equals the struct size before
    // reading any field, and only read plain integer fields.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    if written != size {
        return None;
    }
    Some(ProcInfo {
        ppid: info.pbi_ppid as i32,
        tty: tty_path_for_dev(info.e_tdev),
    })
}

/// `NODEV` (`(dev_t)-1`) as the unsigned `e_tdev` field carries it: a
/// process with no controlling terminal.
const NODEV_U32: u32 = u32::MAX;

/// Turn a controlling-tty device number into its `/dev/ttysNNN` path
/// (§2/§7-7) via `devname(3)`, or `None` when the process has no controlling
/// terminal. AppleScript's `tty of tab` reports this same `/dev/ttysNNN`
/// form, so the two sides match without further normalization (§7-7).
fn tty_path_for_dev(e_tdev: u32) -> Option<String> {
    if e_tdev == NODEV_U32 {
        return None;
    }
    // SAFETY: `devname` returns a pointer into a static buffer (or null); we
    // copy it out immediately into an owned CStr/String and never retain the
    // raw pointer.
    let name_ptr = unsafe { libc::devname(e_tdev as libc::dev_t, libc::S_IFCHR) };
    if name_ptr.is_null() {
        return None;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(name_ptr) }.to_str().ok()?;
    if name.is_empty() || name == "??" {
        return None;
    }
    Some(format!("/dev/{name}"))
}

/// The current time in epoch seconds (0 if the clock is before the epoch).
pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn claude() -> ControllingProcess {
        ControllingProcess { pid: 48213, tty: "/dev/ttys005".into() }
    }

    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    }

    const STOP_JSON: &[u8] = br#"{"session_id":"s1","cwd":"/c","hook_event_name":"Stop"}"#;

    #[test]
    fn builds_the_request_from_the_payload_env_walk_and_clock() {
        let r = build_request(
            Some("Stop"),
            STOP_JSON,
            lookup(&[
                ("TERM_PROGRAM", "iTerm.app"),
                ("ITERM_SESSION_ID", "w0t0p0:UUID"),
                ("TERM_SESSION_ID", "not-collected"),
            ]),
            || Some(claude()),
            1751600000,
        )
        .expect("a valid hook must be sent");
        assert_eq!(
            r,
            HookRequest {
                event: HookEvent::Stop,
                payload: serde_json::json!({"session_id": "s1", "cwd": "/c", "hook_event_name": "Stop"}),
                env: HookEnv {
                    term_program: Some("iTerm.app".into()),
                    term_program_version: None,
                    iterm_session_id: Some("w0t0p0:UUID".into()),
                    claude_code_entrypoint: None,
                },
                pid: Some(48213),
                tty: Some("/dev/ttys005".into()),
                ts: 1751600000,
            }
        );
    }

    #[test]
    fn collects_all_four_variables_and_skips_empty_ones() {
        let r = build_request(
            Some("SessionStart"),
            STOP_JSON,
            lookup(&[
                ("TERM_PROGRAM", "ghostty"),
                ("TERM_PROGRAM_VERSION", "1.4.0"),
                ("ITERM_SESSION_ID", ""),
                ("CLAUDE_CODE_ENTRYPOINT", "cli"),
            ]),
            || Some(claude()),
            1,
        )
        .unwrap();
        assert_eq!(
            r.env,
            HookEnv {
                term_program: Some("ghostty".into()),
                term_program_version: Some("1.4.0".into()),
                iterm_session_id: None,
                claude_code_entrypoint: Some("cli".into()),
            }
        );
    }

    #[test]
    fn removes_tool_input_and_tool_response_before_sending() {
        let stdin = br#"{"session_id":"s1","cwd":"/c","tool_name":"Bash","tool_input":{"command":"ls"},"tool_response":{"stdout":"x"}}"#;
        let r = build_request(Some("PostToolUse"), stdin, lookup(&[]), || Some(claude()), 1).unwrap();
        assert_eq!(r.payload, serde_json::json!({"session_id": "s1", "cwd": "/c", "tool_name": "Bash"}));
    }

    #[test]
    fn a_walk_without_a_controlling_terminal_leaves_out_pid_and_tty() {
        let r = build_request(Some("SessionEnd"), STOP_JSON, lookup(&[]), || None, 1).unwrap();
        assert_eq!((r.pid, r.tty), (None, None));
    }

    #[test]
    fn a_non_interactive_session_is_sent_without_running_the_walk() {
        let walked = Cell::new(false);
        let r = build_request(
            Some("Stop"),
            STOP_JSON,
            lookup(&[("CLAUDE_CODE_ENTRYPOINT", "sdk-cli"), ("TERM_PROGRAM", "iTerm.app")]),
            || {
                walked.set(true);
                Some(claude())
            },
            1,
        )
        .expect("sent, so the daemon decides");
        assert!(!walked.get(), "the walk must not run for sdk-cli");
        assert_eq!((r.pid, r.tty), (None, None));
        assert_eq!(r.env.claude_code_entrypoint.as_deref(), Some("sdk-cli"));
    }

    #[test]
    fn other_entrypoints_run_the_walk() {
        for value in ["", "cli", "claude-vscode", "SDK-CLI"] {
            let walked = Cell::new(false);
            let r = build_request(
                Some("Stop"),
                STOP_JSON,
                lookup(&[("CLAUDE_CODE_ENTRYPOINT", value)]),
                || {
                    walked.set(true);
                    Some(claude())
                },
                1,
            )
            .unwrap();
            assert!(walked.get(), "entrypoint {value:?}");
            assert_eq!(r.pid, Some(48213), "entrypoint {value:?}");
        }
    }

    #[test]
    fn nothing_is_built_without_a_valid_event_or_json() {
        let walk = || Some(claude());
        assert_eq!(build_request(None, STOP_JSON, lookup(&[]), walk, 1), None);
        assert_eq!(build_request(Some("Unknown"), STOP_JSON, lookup(&[]), walk, 1), None);
        assert_eq!(build_request(Some("stop"), STOP_JSON, lookup(&[]), walk, 1), None);
        assert_eq!(build_request(Some("Stop"), b"not json", lookup(&[]), walk, 1), None);
        assert_eq!(build_request(Some("Stop"), b"", lookup(&[]), walk, 1), None);
    }

    #[test]
    fn any_json_value_is_forwarded_for_the_daemon_to_judge() {
        // Only the JSON syntax is the hook's business; a payload without
        // session_id is the daemon's to ignore (§4.1).
        let r = build_request(Some("Stop"), b"[1,2]", lookup(&[]), || Some(claude()), 1).unwrap();
        assert_eq!(r.payload, serde_json::json!([1, 2]));
    }

    #[test]
    fn run_sends_one_encoded_hook_line() {
        let mut sent = Vec::new();
        run(Some("Stop"), STOP_JSON, lookup(&[]), || Some(claude()), 7, |line| sent.push(line));
        assert_eq!(sent.len(), 1);
        assert!(sent[0].ends_with('\n') && sent[0].matches('\n').count() == 1, "{:?}", sent[0]);
        let Request::Hook(r) = codec::decode_line(&sent[0]).unwrap() else { panic!("expected a hook request") };
        assert_eq!(r.event, HookEvent::Stop);
        assert_eq!(r.ts, 7);
    }

    #[test]
    fn run_sends_nothing_and_does_not_read_stdin_without_a_valid_event() {
        struct PanicsOnRead;
        impl Read for PanicsOnRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("stdin must not be read");
            }
        }
        for arg in [None, Some("NotAnEvent")] {
            run(arg, PanicsOnRead, lookup(&[]), || Some(claude()), 1, |_| panic!("nothing must be sent"));
        }
    }

    #[test]
    fn run_sends_nothing_when_stdin_fails_or_is_not_json() {
        struct FailingRead;
        impl Read for FailingRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("broken stdin"))
            }
        }
        run(Some("Stop"), FailingRead, lookup(&[]), || Some(claude()), 1, |_| panic!("nothing must be sent"));
        run(Some("Stop"), &b"{"[..], lookup(&[]), || Some(claude()), 1, |_| panic!("nothing must be sent"));
    }

    #[test]
    fn guarded_swallows_a_panic() {
        guarded(|| panic!("boom"));
    }

    #[test]
    fn socket_path_prefers_the_state_dir_override() {
        let path = socket_path(|name| match name {
            "SHIIBAR_CC_STATE_DIR" => Some("/tmp/example-state".into()),
            "HOME" => Some("/Users/example".into()),
            _ => None,
        });
        assert_eq!(path, PathBuf::from("/tmp/example-state/shiibar-ccd.sock"));

        let path = socket_path(|name| (name == "HOME").then(|| "/Users/example".into()));
        assert_eq!(path, PathBuf::from("/Users/example/.local/state/shiibar-cc/shiibar-ccd.sock"));
    }

    #[test]
    fn send_with_timeout_gives_up_silently_when_there_is_no_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        send_with_timeout("{}\n".into(), dir.path().join("shiibar-ccd.sock"), SEND_TIMEOUT);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn send_with_timeout_writes_the_line_to_a_listening_socket() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("shiibar-ccd.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        send_with_timeout("{\"cmd\":\"hook\"}\n".into(), sock, SEND_TIMEOUT);
        let (mut stream, _) = listener.accept().unwrap();
        let mut got = String::new();
        stream.read_to_string(&mut got).unwrap();
        assert_eq!(got, "{\"cmd\":\"hook\"}\n");
    }

    #[test]
    fn proc_info_reads_the_current_process_and_reports_a_real_parent() {
        // Self-check of the libproc layer the pure walk depends on: reading
        // THIS process's own info must succeed and report a positive parent
        // pid. It only reads the current process's info.
        let info = proc_info(std::process::id() as i32).expect("own process must be inspectable");
        assert!(info.ppid > 0, "a running process has a real parent pid");
        // The controlling tty depends on how the tests were started; when
        // present it must be a `/dev/` path (never a bare name or `??`).
        if let Some(tty) = info.tty {
            assert!(tty.starts_with("/dev/"), "tty must be an absolute /dev path, got {tty:?}");
        }
    }

    #[test]
    fn tty_path_for_dev_maps_nodev_to_none() {
        assert_eq!(tty_path_for_dev(NODEV_U32), None);
    }

    #[test]
    fn ancestor_walk_from_this_process_terminates_within_the_limit() {
        // Over the real process tree with the real lookup: the walk must
        // terminate (Some or None) without panicking or looping.
        let _ = resolve_controlling_process();
    }
}
