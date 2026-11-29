//! The terminal operation requests and doctor over the socket (DESIGN.md
//! §4.2): `focus` applies `seen` before it answers on success and only then,
//! `focused` / `open_resume_window` / `doctor` answer with structured
//! values, a TCC denial is an `ok` outcome, and a slow terminal operation
//! does not hold up the state requests. The AppleScript runner is the
//! harness's `FakeTerminal`; no real `osascript` runs.

mod support;

use shiibar_cc_proto::{
    AckResponse, Agent, CheckStatus, DoctorResponse, FocusOutcome, FocusResponse, FocusedResponse, HookEnv,
    HookEvent, ListResponse, Request, ResumeOutcome, ResumeResponse, TerminalKind,
};
use shiibar_ccd::clock::SystemClock;
use shiibar_ccd::terminal::AppleScriptOutput;
use std::sync::Arc;
use std::time::Duration;
use support::{TestDaemon, hook_request, load_fixture};

const TARGET: &str = "iterm2:11111111-1111-1111-1111-111111111111";
const ITERM_SESSION_ID: &str = "w0t0p0:11111111-1111-1111-1111-111111111111";
const HOOK_PROCESS: (u32, &str) = (4242, "/dev/ttys000");

fn iterm_env() -> HookEnv {
    support::iterm_env(ITERM_SESSION_ID)
}

fn out(success: bool, stdout: &str, stderr: &str) -> AppleScriptOutput {
    AppleScriptOutput {
        success,
        stdout: stdout.to_string(),
        stderr: stderr.to_string(),
    }
}

/// iTerm2 is running and answers its focus script with `focus_stdout` (or
/// with a failure carrying `focus_stderr`).
fn iterm2_answers(focus: AppleScriptOutput) -> impl Fn(&str) -> AppleScriptOutput + Send + Sync + 'static {
    let running = shiibar_ccd::iterm2::build_running_script();
    move |script: &str| {
        if script == running {
            out(true, "RUNNING\n", "")
        } else {
            focus.clone()
        }
    }
}

/// Register `TARGET` as waiting with the unreviewed flag (a permission
/// prompt).
async fn register_unreviewed(daemon: &TestDaemon) {
    let raw = load_fixture("notification_permission_prompt.json");
    daemon
        .hook(hook_request(HookEvent::Notification, raw, iterm_env(), Some(HOOK_PROCESS), 1))
        .await;
    // The hook has no response; wait until `list` shows it applied.
    for _ in 0..200 {
        if agent(daemon).await.is_some_and(|a| a.unreviewed) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the hook was not applied");
}

async fn agent(daemon: &TestDaemon) -> Option<Agent> {
    let list: ListResponse = daemon.request(&Request::List).await.unwrap();
    list.agents.into_iter().find(|a| a.target == TARGET)
}

fn focus(target: &str) -> Request {
    Request::Focus {
        target: target.to_string(),
    }
}

#[tokio::test]
async fn a_successful_focus_applies_seen_before_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    register_unreviewed(&daemon).await;
    daemon.terminal.answer(iterm2_answers(out(true, "FOUND\n", "")));

    let resp: FocusResponse = daemon.request(&focus(TARGET)).await.unwrap();
    assert_eq!(
        resp,
        FocusResponse {
            ok: true,
            focus: FocusOutcome::Focused,
            message: None
        }
    );
    // Already cleared when the answer arrives: no waiting needed.
    assert!(!agent(&daemon).await.unwrap().unreviewed);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_focus_that_does_not_reach_the_tab_leaves_the_flag() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    register_unreviewed(&daemon).await;

    daemon.terminal.answer(iterm2_answers(out(true, "NOTFOUND\n", "")));
    let resp: FocusResponse = daemon.request(&focus(TARGET)).await.unwrap();
    assert_eq!(resp.focus, FocusOutcome::NotFound);
    assert_eq!(resp.message, None);

    daemon.terminal.answer(iterm2_answers(out(
        false,
        "",
        "Not authorized to send Apple events to iTerm2. (-1743)",
    )));
    let resp: FocusResponse = daemon.request(&focus(TARGET)).await.unwrap();
    assert!(resp.ok, "a TCC denial is an ok outcome");
    assert_eq!(resp.focus, FocusOutcome::PermissionDenied);
    assert_eq!(
        resp.message.as_deref(),
        Some(shiibar_ccd::operations::PERMISSION_DENIED_MESSAGE)
    );

    daemon.terminal.answer(iterm2_answers(out(false, "", "some other osascript error")));
    let resp: serde_json::Value = daemon.request(&focus(TARGET)).await.unwrap();
    assert_eq!(resp["ok"], false);
    assert!(resp["error"].as_str().unwrap().contains("some other osascript error"));

    assert!(agent(&daemon).await.unwrap().unreviewed);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn process_unknown_prefix_and_empty_targets_run_no_osascript() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;

    let resp: FocusResponse = daemon.request(&focus("process:48213")).await.unwrap();
    assert_eq!(resp.focus, FocusOutcome::NotJumpable);
    assert_eq!(resp.message.as_deref(), Some(shiibar_ccd::operations::NOT_JUMPABLE_MESSAGE));

    for target in ["tmux:%3", ""] {
        let resp: FocusResponse = daemon.request(&focus(target)).await.unwrap();
        assert_eq!(resp.focus, FocusOutcome::NotFound, "{target:?}");
    }
    assert!(daemon.terminal.scripts().is_empty());
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn state_requests_are_answered_while_a_terminal_operation_runs() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    daemon.terminal.answer(move |_| {
        // Hold the terminal operation until the test lets it go.
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        out(true, "NOT_RUNNING\n", "")
    });

    let sock = daemon.sock_path.clone();
    let pending = tokio::spawn(async move { raw_request(&sock, &focus(TARGET)).await });
    // Wait until the focus has reached the runner.
    for _ in 0..200 {
        if !daemon.terminal.scripts().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!daemon.terminal.scripts().is_empty(), "the focus never reached the runner");

    let ack: AckResponse = tokio::time::timeout(
        Duration::from_secs(2),
        daemon.request(&Request::Seen {
            target: TARGET.to_string(),
        }),
    )
    .await
    .expect("seen must not wait for the terminal operation")
    .unwrap();
    assert!(ack.ok);

    release_tx.send(()).unwrap();
    let resp: FocusResponse = serde_json::from_value(pending.await.unwrap()).unwrap();
    assert_eq!(resp.focus, FocusOutcome::NotFound);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_panic_in_a_terminal_operation_is_the_request_error_and_the_daemon_keeps_serving() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    daemon.terminal.answer(|_| panic!("runner failed in a test"));

    let resp: serde_json::Value = daemon.request(&focus(TARGET)).await.unwrap();
    assert_eq!(resp["ok"], false);
    assert!(resp["error"].as_str().unwrap().contains("runner failed in a test"));

    let list: ListResponse = daemon.request(&Request::List).await.unwrap();
    assert!(list.ok);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn focused_answers_the_target_or_a_permission_denial() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;

    daemon.terminal.answer(iterm2_answers(out(true, "FOCUSED:UUID-1\n", "")));
    let resp: FocusedResponse = daemon.request(&Request::Focused).await.unwrap();
    assert_eq!(
        resp,
        FocusedResponse {
            ok: true,
            target: Some("iterm2:UUID-1".to_string()),
            permission_denied: false
        }
    );

    daemon.terminal.answer(iterm2_answers(out(
        false,
        "",
        "Not authorized to send Apple events to System Events. (-1743)",
    )));
    let resp: FocusedResponse = daemon.request(&Request::Focused).await.unwrap();
    assert_eq!(
        resp,
        FocusedResponse {
            ok: true,
            target: None,
            permission_denied: true
        }
    );
    daemon.shutdown_and_join().await;
}

fn resume(cwd: &str, terminal: TerminalKind, fork: bool) -> Request {
    Request::OpenResumeWindow {
        cwd: cwd.to_string(),
        session_id: "SESSION-1".to_string(),
        terminal,
        fork,
    }
}

#[tokio::test]
async fn open_resume_window_answers_opened_permission_denied_or_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    let cwd = dir.path().to_str().unwrap().to_string();

    daemon.terminal.answer(|_| out(true, "OK\n", ""));
    let resp: ResumeResponse = daemon.request(&resume(&cwd, TerminalKind::Iterm2, true)).await.unwrap();
    assert_eq!(
        resp,
        ResumeResponse {
            ok: true,
            resume: ResumeOutcome::Opened,
            message: None
        }
    );
    let scripts = daemon.terminal.scripts();
    assert!(scripts.last().unwrap().contains("claude --resume 'SESSION-1' --fork-session\""));

    daemon
        .terminal
        .answer(|_| out(false, "", "Not authorized to send Apple events to Terminal. (-1743)"));
    let resp: ResumeResponse = daemon
        .request(&resume(&cwd, TerminalKind::AppleTerminal, false))
        .await
        .unwrap();
    assert_eq!(resp.resume, ResumeOutcome::PermissionDenied);
    assert_eq!(
        resp.message.as_deref(),
        Some(shiibar_ccd::operations::PERMISSION_DENIED_MESSAGE)
    );

    let before = daemon.terminal.scripts().len();
    let resp: serde_json::Value = daemon
        .request(&resume("relative/path", TerminalKind::Iterm2, false))
        .await
        .unwrap();
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["error"], "--cwd must be an absolute path, got 'relative/path'");
    assert_eq!(daemon.terminal.scripts().len(), before, "no osascript for a bad cwd");
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn doctor_reports_the_daemon_as_reachable_and_the_skipped_terminals_as_info() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    daemon.terminal.answer(|_| out(true, "NOT_RUNNING\n", ""));

    let resp: DoctorResponse = daemon.request(&Request::Doctor).await.unwrap();
    assert!(resp.ok);
    let status = |id: &str| resp.checks.iter().find(|c| c.id == id).map(|c| c.status);
    assert_eq!(status("daemon"), Some(CheckStatus::Ok));
    assert_eq!(status("tcc_iterm2"), Some(CheckStatus::Info));
    assert_eq!(status("tcc_apple_terminal"), Some(CheckStatus::Info));
    assert_eq!(status("tcc_ghostty"), Some(CheckStatus::Info));
    // The harness gives the daemon no PATH.
    assert_eq!(status("hook_path"), Some(CheckStatus::Fail));
    let daemon_check = resp.checks.iter().find(|c| c.id == "daemon").unwrap();
    assert!(daemon_check.summary.contains(&daemon.sock_path.display().to_string()));
    daemon.shutdown_and_join().await;
}

/// One request over a fresh connection, answered as raw JSON.
async fn raw_request(sock: &std::path::Path, req: &Request) -> serde_json::Value {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = tokio::net::UnixStream::connect(sock).await.unwrap();
    let line = shiibar_cc_proto::codec::encode_line(req).unwrap();
    stream.write_all(line.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp).await.unwrap();
    serde_json::from_str(&resp).unwrap()
}
