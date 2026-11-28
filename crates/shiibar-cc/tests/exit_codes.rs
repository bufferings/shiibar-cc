//! Black-box exit-code contract tests (DESIGN.md §4.4), against the real
//! compiled `shiibar-cc` and (where needed) a real `shiibar-ccd` subprocess:
//! "daemon absent" => 1 for every subcommand; `wait`'s full 0/1/2/124
//! spread; selector resolution (exact match / `.` / no match / ambiguous).
//!
//! The daemon runs the terminal operations. Its isolated `PATH` has no
//! `osascript`, so `focus`'s 2/3 for a terminal target (no matching session
//! / TCC denied) are tested in the daemon crate with a fake runner instead.
//! A `process:` target is tested here: the daemon answers it before any
//! osascript would run (§4.4). Likewise `resume` is only exercised up to its
//! argument and cwd checks, which come before any osascript.

mod support;

use serde_json::json;
use shiibar_cc_proto::HookEvent;
use std::process::{Command, Stdio};
use support::{TestDaemon, iterm_hook_request, process_hook_request, shiibar_cc};

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// ---- daemon absent => exit 1, for every subcommand ----

#[test]
fn list_exits_1_when_daemon_absent() {
    let dir = tempdir();
    let out = shiibar_cc(dir.path(), &["list"]);
    assert_eq!(out.code, 1);
    assert!(!out.stderr.is_empty());
}

#[test]
fn watch_exits_1_when_daemon_absent() {
    let dir = tempdir();
    let out = shiibar_cc(dir.path(), &["watch"]);
    assert_eq!(out.code, 1);
}

#[test]
fn remove_exits_1_when_daemon_absent() {
    let dir = tempdir();
    let out = shiibar_cc(dir.path(), &["remove", "some-target"]);
    assert_eq!(out.code, 1);
}

#[test]
fn seen_exits_1_when_daemon_absent() {
    let dir = tempdir();
    let out = shiibar_cc(dir.path(), &["seen", "some-target"]);
    assert_eq!(out.code, 1);
}

#[test]
fn wait_exits_1_when_daemon_absent() {
    let dir = tempdir();
    let out = shiibar_cc(
        dir.path(),
        &["wait", "some-target", "--status", "waiting", "--timeout", "2"],
    );
    assert_eq!(out.code, 1);
}

const DAEMON_NOT_RUNNING: &str = shiibar_cc::daemon::DAEMON_NOT_RUNNING;

#[test]
fn the_daemon_operations_exit_1_with_the_daemon_message_when_daemon_absent() {
    let dir = tempdir();
    let commands: [&[&str]; 6] = [
        &["focus", "iterm2:UUID"],
        &["focused"],
        &["resume", "--cwd", "/Users/example/p", "SESSION-1"],
        &["conversations", "search", "rust"],
        &["conversations", "show", "SESSION-1"],
        &["conversations", "index", "--json"],
    ];
    for args in commands {
        let out = shiibar_cc(dir.path(), args);
        assert_eq!(out.code, 1, "{args:?}");
        assert_eq!(out.stderr.trim(), DAEMON_NOT_RUNNING, "{args:?}");
    }
}

// The daemon behind these runs its checks with an isolated PATH and HOME:
// no `osascript`, no `defaults`, no `~/.claude` of the machine.

#[test]
fn doctor_exits_1_when_daemon_absent() {
    let dir = tempdir();
    for args in [&["doctor"][..], &["doctor", "--json"][..]] {
        let out = shiibar_cc(dir.path(), args);
        assert_eq!(out.code, 1, "--json uses the same exit code (§4.4)");
    }
    let out = shiibar_cc(dir.path(), &["doctor"]);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 1, "only the daemon check: {lines:?}");
    assert!(lines[0].starts_with("[fail]"), "{lines:?}");
    assert!(lines[0].contains("open Shiibar CC first"), "{lines:?}");
}

#[test]
fn doctor_exits_0_when_daemon_is_reachable() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(&daemon.state_dir, &["doctor"]);
    assert_eq!(out.code, 0, "{}", out.stdout);
    assert!(
        out.stdout.lines().any(|l| l.starts_with("[ok]   daemon reachable")),
        "{}",
        out.stdout
    );
    let json = shiibar_cc(&daemon.state_dir, &["doctor", "--json"]);
    assert_eq!(json.code, 0, "--json uses the same exit code (§4.4)");
    let value: serde_json::Value = serde_json::from_str(json.stdout.trim()).unwrap();
    let ids: Vec<&str> = value["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.first(), Some(&"daemon"));
    assert!(ids.contains(&"tcc_ghostty") && ids.contains(&"spaces"), "{ids:?}");
}

// ---- wait: 0 / 2 / 124 (1 is covered above) ----

#[test]
fn wait_exits_0_when_already_in_the_wanted_status() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let mut payload = iterm_hook_request(HookEvent::Notification, "t-waiting", "/proj/a", 1);
    payload.payload["notification_type"] = json!("permission_prompt");
    payload.payload["message"] = json!("Bash: rm -rf /");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let out = shiibar_cc(
        &daemon.state_dir,
        &["wait", "iterm2:t-waiting", "--status", "waiting", "--timeout", "5"],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
}

#[test]
fn wait_exits_124_on_timeout() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(
        &daemon.state_dir,
        &[
            "wait",
            "never-appears",
            "--status",
            "waiting",
            "--timeout",
            "1",
        ],
    );
    assert_eq!(out.code, 124, "stderr={}", out.stderr);
}

#[test]
fn wait_exits_2_when_the_target_is_removed_while_waiting() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-removed", "/proj/b", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let out = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            daemon.remove("iterm2:t-removed");
        });
        shiibar_cc(
            &daemon.state_dir,
            &["wait", "iterm2:t-removed", "--status", "waiting", "--timeout", "5"],
        )
    });
    assert_eq!(out.code, 2, "stderr={}", out.stderr);
}

// ---- selector resolution: exact / `.` / no match / ambiguous ----

#[test]
fn remove_exits_2_when_selector_matches_nothing() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(&daemon.state_dir, &["remove", "no-such-target"]);
    assert_eq!(out.code, 2);
}

#[test]
fn remove_succeeds_with_an_exact_target_selector() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-exact", "/proj/c", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let out = shiibar_cc(&daemon.state_dir, &["remove", "iterm2:t-exact"]);
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
}

#[test]
fn dot_selector_resolves_by_current_directory() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let cwd = tempdir();
    // Canonicalize: macOS's tempdir often lives under a symlinked prefix
    // (`/var` -> `/private/var`), and `std::env::current_dir()` inside the
    // spawned process reports the resolved path — so the `cwd` recorded
    // by a report must match that, or `.` resolution never matches (this
    // is purely a test-harness wrinkle; real hook `cwd` values and the
    // CLI's `current_dir()` are always consistent with each other).
    let canonical_cwd = cwd.path().canonicalize().unwrap();
    let mut payload = iterm_hook_request(
        HookEvent::SessionStart,
        "t-dot",
        canonical_cwd.to_str().unwrap(),
        1,
    );
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let output = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .args(["remove", "."])
        .current_dir(cwd.path())
        .env("SHIIBAR_CC_STATE_DIR", &daemon.state_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(output.code(), Some(0));
}

#[test]
fn dot_selector_is_exit_1_when_ambiguous() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let cwd = tempdir();
    let canonical_cwd = cwd.path().canonicalize().unwrap();
    for (i, target) in ["t-a", "t-b"].iter().enumerate() {
        let mut payload = iterm_hook_request(
            HookEvent::SessionStart,
            target,
            canonical_cwd.to_str().unwrap(),
            1 + i as i64,
        );
        payload.payload["source"] = json!("startup");
        daemon.hook(payload);
    }
    std::thread::sleep(std::time::Duration::from_millis(150));

    let output = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .args(["remove", "."])
        .current_dir(cwd.path())
        .env("SHIIBAR_CC_STATE_DIR", &daemon.state_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(output.code(), Some(1));
}

#[test]
fn seen_exits_2_when_selector_matches_nothing() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(&daemon.state_dir, &["seen", "no-such-target"]);
    assert_eq!(out.code, 2);
}

#[test]
fn seen_succeeds_with_an_exact_target_selector() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-seen", "/proj/f", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let out = shiibar_cc(&daemon.state_dir, &["seen", "iterm2:t-seen"]);
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
}

// ---- list ----

#[test]
fn list_json_forwards_the_wire_response() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-json", "/proj/d", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let out = shiibar_cc(&daemon.state_dir, &["list", "--json"]);
    assert_eq!(out.code, 0);
    let value: serde_json::Value = serde_json::from_str(out.stdout.trim()).expect("valid JSON");
    assert_eq!(value["ok"], true);
    assert_eq!(value["agents"][0]["target"], "iterm2:t-json");
}

#[test]
fn list_text_form_shows_status_and_target() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-text", "/proj/e", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));

    let out = shiibar_cc(&daemon.state_dir, &["list"]);
    assert_eq!(out.code, 0);
    assert!(out.stdout.contains("idle"));
    assert!(out.stdout.contains("iterm2:t-text"));
}

// ---- `process:` targets (DESIGN.md §2/§4.4) ----

/// The stderr `focus` prints for a `process:` target (§4.4), as the
/// library defines it.
const PROCESS_TARGET_MESSAGE: &str = shiibar_cc::focus_cmd::PROCESS_TARGET_MESSAGE;

/// Register `process:<pid>` with a SessionStart, the way a hook in a
/// terminal shiibar can't drive reports it (§4.1).
fn register_process_session(daemon: &TestDaemon, pid: u32, cwd: &str) {
    let mut payload = process_hook_request(HookEvent::SessionStart, pid, cwd, 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    std::thread::sleep(std::time::Duration::from_millis(100));
}

#[test]
fn focus_with_an_exact_process_target_is_exit_2_with_its_own_message() {
    // The daemon rejects a `process:` target before any osascript would
    // run (§4.4).
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(&daemon.state_dir, &["focus", "process:48213"]);
    assert_eq!(out.code, 2, "stderr={}", out.stderr);
    assert_eq!(out.stderr.trim(), PROCESS_TARGET_MESSAGE);
    assert!(
        !out.stderr.contains("tab may be closed"),
        "must differ from the closed-tab message: {}",
        out.stderr
    );
}

#[test]
fn focus_dot_resolving_to_a_process_entry_is_exit_2_with_its_own_message() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let cwd = tempdir();
    // See `dot_selector_resolves_by_current_directory` for why the cwd is
    // canonicalized.
    let canonical_cwd = cwd.path().canonicalize().unwrap();
    register_process_session(&daemon, 48213, canonical_cwd.to_str().unwrap());

    let output = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .args(["focus", "."])
        .current_dir(cwd.path())
        .env("SHIIBAR_CC_STATE_DIR", &daemon.state_dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr={stderr}");
    assert_eq!(stderr.trim(), PROCESS_TARGET_MESSAGE);
}

#[test]
fn seen_works_on_a_process_target() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    daemon.hook(process_hook_request(HookEvent::Stop, 48213, "/proj/g", 1));
    std::thread::sleep(std::time::Duration::from_millis(100));

    let before = shiibar_cc(&daemon.state_dir, &["list", "--json"]);
    let value: serde_json::Value = serde_json::from_str(before.stdout.trim()).unwrap();
    assert_eq!(value["agents"][0]["target"], "process:48213");
    assert_eq!(value["agents"][0]["unreviewed"], true, "a completed Stop raises the flag");

    let out = shiibar_cc(&daemon.state_dir, &["seen", "process:48213"]);
    assert_eq!(out.code, 0, "stderr={}", out.stderr);

    let after = shiibar_cc(&daemon.state_dir, &["list", "--json"]);
    let value: serde_json::Value = serde_json::from_str(after.stdout.trim()).unwrap();
    assert_eq!(value["agents"][0]["unreviewed"], false);
}

#[test]
fn remove_works_on_a_process_target() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    register_process_session(&daemon, 48213, "/proj/h");

    let out = shiibar_cc(&daemon.state_dir, &["remove", "process:48213"]);
    assert_eq!(out.code, 0, "stderr={}", out.stderr);

    let list = shiibar_cc(&daemon.state_dir, &["list", "--json"]);
    let value: serde_json::Value = serde_json::from_str(list.stdout.trim()).unwrap();
    assert_eq!(value["agents"].as_array().unwrap().len(), 0);
}

#[test]
fn wait_works_on_a_process_target() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    register_process_session(&daemon, 48213, "/proj/i");

    let out = shiibar_cc(
        &daemon.state_dir,
        &["wait", "process:48213", "--status", "idle", "--timeout", "5"],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
}

#[test]
fn wait_on_the_old_target_ends_as_removed_when_the_entry_is_rekeyed() {
    // §3.6 "merging by pid": a complete reconcile that finds the session's
    // tty in a terminal scan rekeys the `process:` entry to the terminal
    // target. For a `wait` on the old target that is an `agent_removed`, so
    // it ends with exit 2 like any removal (§4.4).
    //
    // The daemon gathers itself (§4.2), so its `claude`, `ps` and
    // `osascript` are stand-ins: `claude` fails (no round applies) until
    // the test creates the `listed` file, then lists the session; `ps`
    // puts pid 48213 on ttys004; iTerm2 runs with that tty in session
    // REKEY-UUID, Terminal.app has no tabs, and Ghostty is not running.
    let dir = tempdir();
    let listed = dir.path().join("listed");
    let claude = format!(
        "#!/bin/sh\nif [ -f '{}' ]; then\n  printf '%s' '[{{\"sessionId\":\"sess-1\",\"cwd\":\"/proj/j\",\"pid\":48213,\"status\":\"idle\"}}]'\nelse\n  exit 1\nfi\n",
        listed.display()
    );
    let ps = "#!/bin/sh\nprintf '48213 ttys004\\n'\n";
    let osascript = "#!/bin/sh\nscript=$(/bin/cat)\ncase \"$script\" in\n  *'\"Ghostty\"'*) printf 'NOT_RUNNING\\n' ;;\n  *'\"Terminal\"'*) printf 'DONE\\t0\\n' ;;\n  *'return \"RUNNING\"'*) printf 'RUNNING\\n' ;;\n  *) printf 'SESSION\\t/dev/ttys004\\tREKEY-UUID\\nDONE\\t0\\n' ;;\nesac\n";
    let daemon = TestDaemon::start_with_tools(dir.path(), &[("claude", &claude), ("ps", ps), ("osascript", osascript)]);
    register_process_session(&daemon, 48213, "/proj/j");

    let out = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::write(&listed, "").unwrap();
            let resp: serde_json::Value = serde_json::from_str(daemon.reconcile().trim_end()).unwrap();
            assert_eq!(resp["reconcile"]["complete"], true, "{resp}");
        });
        shiibar_cc(
            &daemon.state_dir,
            &["wait", "process:48213", "--status", "waiting", "--timeout", "5"],
        )
    });
    assert_eq!(out.code, 2, "stderr={}", out.stderr);

    // The entry lives on under the new target.
    let list = shiibar_cc(&daemon.state_dir, &["list", "--json"]);
    let value: serde_json::Value = serde_json::from_str(list.stdout.trim()).unwrap();
    let agents = value["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["target"], "iterm2:REKEY-UUID");
}

#[test]
fn reconcile_exits_1_when_the_daemons_gather_fails() {
    // §4.4: the CLI only asks; the daemon gathers. Its isolated PATH has no
    // `claude`, so the round's gather fails and the response carries the
    // error.
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(&daemon.state_dir, &["reconcile"]);
    assert_eq!(out.code, 1, "stderr={}", out.stderr);
    assert!(out.stderr.contains("claude agents could not be run"), "{}", out.stderr);
}

#[test]
fn reconcile_exits_1_when_daemon_absent() {
    let dir = tempdir();
    let out = shiibar_cc(dir.path(), &["reconcile"]);
    assert_eq!(out.code, 1, "stderr={}", out.stderr);
}

// ---- resume --terminal ghostty (DESIGN.md §4.4), up to the checks that
// precede any osascript ----

#[test]
fn resume_accepts_terminal_ghostty_and_checks_the_cwd_before_anything_else() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(
        &daemon.state_dir,
        &["resume", "--cwd", "relative/path", "--terminal", "ghostty", "SESSION-1"],
    );
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("--cwd must be an absolute path"),
        "ghostty must be accepted as a --terminal value: {}",
        out.stderr
    );
}

#[test]
fn resume_usage_lists_ghostty() {
    let dir = tempdir();
    let out = shiibar_cc(dir.path(), &["resume"]);
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains("usage: shiibar-cc resume --cwd <dir> [--terminal iterm2|apple-terminal|ghostty] [--fork] <session-id>"),
        "{}",
        out.stderr
    );
}
