//! Black-box exit-code contract tests (DESIGN.md §4.4), against the real
//! compiled `shiibar-cc` and (where needed) a real `shiibar-ccd` subprocess:
//! "daemon absent" => 1 with the same message for every subcommand except
//! doctor; `subscribe`'s line JSON; selector resolution (exact match / `.` /
//! no match / ambiguous).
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
use support::{SubscribeCli, TestDaemon, iterm_hook_request, process_hook_request, shiibar_cc};

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// ---- daemon absent => exit 1, for every subcommand ----

const DAEMON_NOT_RUNNING: &str = shiibar_cc::daemon::DAEMON_NOT_RUNNING;

#[test]
fn every_subcommand_but_doctor_exits_1_with_the_daemon_message_when_daemon_absent() {
    let dir = tempdir();
    let commands: [&[&str]; 20] = [
        &["list"],
        &["list", "--json"],
        &["subscribe"],
        &["subscribe", "--json"],
        &["remove", "some-target"],
        &["seen", "some-target"],
        &["reconcile"],
        &["focus", "iterm2:UUID"],
        &["focus", "."],
        &["focused"],
        &["resume", "--cwd", "/Users/example/p", "SESSION-1"],
        &["conversations", "search", "rust"],
        &["conversations", "show", "SESSION-1"],
        &["conversations", "index", "--json"],
        &["conversations", "star", "SESSION-1"],
        &["conversations", "unstar", "SESSION-1"],
        &["conversations", "archive", "SESSION-1"],
        &["conversations", "unarchive", "SESSION-1"],
        &["conversations", "starred"],
        &["conversations", "archived", "--json"],
    ];
    for args in commands {
        let out = shiibar_cc(dir.path(), args);
        assert_eq!(out.code, 1, "{args:?}");
        assert_eq!(out.stderr.trim(), DAEMON_NOT_RUNNING, "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {}", out.stdout);
    }
}

#[test]
fn the_removed_subcommands_are_unknown() {
    // Neither `watch` nor `wait` is a subcommand (DESIGN.md §4.4; `subscribe`
    // has no alias): both print the usage, like any unknown subcommand.
    let dir = tempdir();
    for args in [
        &["watch"][..],
        &["wait", "some-target", "--status", "idle"][..],
    ] {
        let out = shiibar_cc(dir.path(), args);
        assert_eq!(out.code, 1, "{args:?}");
        assert!(
            out.stderr.starts_with("usage: shiibar-cc <list|subscribe|"),
            "{args:?}: {}",
            out.stderr
        );
    }
}

#[test]
fn subscribe_rejects_unknown_arguments_with_its_usage() {
    let dir = tempdir();
    for args in [&["subscribe", "--jsn"][..], &["subscribe", "extra"][..]] {
        let out = shiibar_cc(dir.path(), args);
        assert_eq!(out.code, 1, "{args:?}");
        assert_eq!(out.stderr.trim(), "usage: shiibar-cc subscribe [--json]", "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}: {}", out.stdout);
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
        out.stdout
            .lines()
            .any(|l| l.starts_with("[ok]   daemon reachable")),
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
    assert!(
        ids.contains(&"tcc_ghostty") && ids.contains(&"spaces"),
        "{ids:?}"
    );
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
    assert_eq!(
        value["agents"][0]["unreviewed"], true,
        "a completed Stop raises the flag"
    );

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
fn a_rekeyed_entry_is_streamed_as_removed_and_answers_only_to_its_new_target() {
    // §3.6 "merging by pid": a complete reconcile that finds the session's
    // tty in a terminal scan rekeys the `process:` entry to the terminal
    // target. `subscribe` prints the `agent_removed` with reason `rekey` and
    // `to`, then the new target's `status_changed` (§4.2); afterwards the
    // old target matches nothing (§4.2 "the target after a rekey").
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
    let daemon = TestDaemon::start_with_tools(
        dir.path(),
        &[("claude", &claude), ("ps", ps), ("osascript", osascript)],
    );
    register_process_session(&daemon, 48213, "/proj/j");

    let sub = SubscribeCli::start_json(&daemon.state_dir);
    let snapshot = sub.next_line();
    assert_eq!(snapshot["event"], "snapshot", "{snapshot}");
    assert_eq!(
        snapshot["agents"][0]["target"], "process:48213",
        "{snapshot}"
    );

    std::fs::write(&listed, "").unwrap();
    let resp: serde_json::Value = serde_json::from_str(daemon.reconcile().trim_end()).unwrap();
    assert_eq!(resp["reconcile"]["complete"], true, "{resp}");

    let removed = sub.next_line();
    assert_eq!(removed["event"], "agent_removed", "{removed}");
    assert_eq!(removed["target"], "process:48213", "{removed}");
    assert_eq!(removed["reason"], "rekey", "{removed}");
    assert_eq!(removed["to"], "iterm2:REKEY-UUID", "{removed}");
    let changed = sub.next_line();
    assert_eq!(changed["event"], "status_changed", "{changed}");
    assert_eq!(changed["agent"]["target"], "iterm2:REKEY-UUID", "{changed}");

    // The entry lives on under the new target only.
    let list = shiibar_cc(&daemon.state_dir, &["list", "--json"]);
    let value: serde_json::Value = serde_json::from_str(list.stdout.trim()).unwrap();
    let agents = value["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["target"], "iterm2:REKEY-UUID");
    let seen_old = shiibar_cc(&daemon.state_dir, &["seen", "process:48213"]);
    assert_eq!(seen_old.code, 2, "stderr={}", seen_old.stderr);
}

// ---- subscribe (DESIGN.md §4.4) ----

#[test]
fn subscribe_prints_the_snapshot_then_each_event_as_one_text_line() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let sub = SubscribeCli::start(&daemon.state_dir);

    // The startup round of this daemon fails its gather (no `claude`).
    let snapshot = sub.next_text_line();
    assert!(snapshot.starts_with("snapshot agents=0 starred=0 archived=0 complete=false error="), "{snapshot}");

    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-sub", "/proj/k", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    assert_eq!(sub.next_text_line(), "status_changed iterm2:t-sub idle unreviewed=false proj/k");

    daemon.remove("iterm2:t-sub");
    assert_eq!(sub.next_text_line(), "agent_removed iterm2:t-sub remove");
}

#[test]
fn subscribe_json_prints_the_snapshot_then_each_event_as_one_json_line() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let sub = SubscribeCli::start_json(&daemon.state_dir);

    let snapshot = sub.next_line();
    assert_eq!(snapshot["event"], "snapshot", "{snapshot}");
    assert_eq!(snapshot["agents"], json!([]), "{snapshot}");

    let mut payload = iterm_hook_request(HookEvent::SessionStart, "t-sub", "/proj/k", 1);
    payload.payload["source"] = json!("startup");
    daemon.hook(payload);
    let changed = sub.next_line();
    assert_eq!(changed["event"], "status_changed", "{changed}");
    assert_eq!(changed["agent"]["target"], "iterm2:t-sub", "{changed}");
    assert_eq!(changed["agent"]["status"], "idle", "{changed}");

    daemon.remove("iterm2:t-sub");
    let removed = sub.next_line();
    assert_eq!(removed["event"], "agent_removed", "{removed}");
    assert_eq!(removed["target"], "iterm2:t-sub", "{removed}");
    assert_eq!(removed["reason"], "remove", "{removed}");
}

#[test]
fn subscribe_exits_1_when_the_daemon_closes_the_connection() {
    let dir = tempdir();
    let mut daemon = TestDaemon::start(dir.path());
    let sub = SubscribeCli::start_json(&daemon.state_dir);
    assert_eq!(sub.next_line()["event"], "snapshot");

    daemon.shutdown();
    let (code, stderr) = sub.wait_exit();
    assert_eq!(code, 1, "stderr={stderr}");
    assert!(stderr.starts_with("shiibar-cc subscribe: "), "{stderr}");
}

// ---- focus `.` / focused (DESIGN.md §4.4) ----

#[test]
fn focus_dot_is_exit_2_when_no_agent_has_the_current_directory() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let cwd = tempdir();
    let output = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .args(["focus", "."])
        .current_dir(cwd.path())
        .env("SHIIBAR_CC_STATE_DIR", &daemon.state_dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr={stderr}");
    assert_eq!(
        stderr.trim(),
        "shiibar-cc focus: no agent matches the given selector"
    );
}

#[test]
fn focused_prints_the_target_with_exit_0() {
    // The daemon's osascript stand-in: iTerm2 runs, is frontmost, and its
    // front session is FRONT-UUID.
    let dir = tempdir();
    let osascript = "#!/bin/sh\nscript=$(/bin/cat)\ncase \"$script\" in\n  *'return \"RUNNING\"'*) printf 'RUNNING\\n' ;;\n  *) printf 'FOCUSED:FRONT-UUID\\n' ;;\nesac\n";
    let daemon = TestDaemon::start_with_tools(dir.path(), &[("osascript", osascript)]);
    let out = shiibar_cc(&daemon.state_dir, &["focused"]);
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert_eq!(out.stdout, "iterm2:FRONT-UUID\n");
}

#[test]
fn focused_is_exit_2_without_output_when_no_supported_terminal_is_frontmost() {
    // The daemon's osascript stand-in: iTerm2 and Ghostty are not running,
    // and Terminal.app is not frontmost.
    let dir = tempdir();
    let osascript = "#!/bin/sh\nscript=$(/bin/cat)\ncase \"$script\" in\n  *'\"Terminal\"'*) printf 'NONE\\n' ;;\n  *) printf 'NOT_RUNNING\\n' ;;\nesac\n";
    let daemon = TestDaemon::start_with_tools(dir.path(), &[("osascript", osascript)]);
    let out = shiibar_cc(&daemon.state_dir, &["focused"]);
    assert_eq!(out.code, 2, "stderr={}", out.stderr);
    assert!(out.stdout.is_empty(), "{}", out.stdout);
}

#[test]
fn focused_is_exit_1_when_the_daemon_cannot_run_the_terminal_query() {
    // The daemon's isolated PATH has no osascript: an `{"ok":false}` answer.
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(&daemon.state_dir, &["focused"]);
    assert_eq!(out.code, 1, "stderr={}", out.stderr);
    assert!(
        out.stderr.starts_with("shiibar-cc focused: "),
        "{}",
        out.stderr
    );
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
    assert!(
        out.stderr.contains("claude agents could not be run"),
        "{}",
        out.stderr
    );
}

// ---- resume --terminal ghostty (DESIGN.md §4.4), up to the checks that
// precede any osascript ----

#[test]
fn resume_accepts_terminal_ghostty_and_checks_the_cwd_before_anything_else() {
    let dir = tempdir();
    let daemon = TestDaemon::start(dir.path());
    let out = shiibar_cc(
        &daemon.state_dir,
        &[
            "resume",
            "--cwd",
            "relative/path",
            "--terminal",
            "ghostty",
            "SESSION-1",
        ],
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

// ---- setup: needs no daemon; reads $HOME/.claude/settings.json and runs
// `claude` from PATH. HOME and PATH point into a temp dir, and `claude` is a
// script that only records its arguments ----

/// A temp HOME and a PATH holding only a fake `claude` that appends its
/// arguments to `claude.log`, prints `listing` for `plugin marketplace list
/// --json`, and exits with `exit_code`.
fn fake_claude_env(
    root: &std::path::Path,
    exit_code: i32,
    listing: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let home = root.join("home");
    let bin = root.join("bin");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let log = root.join("claude.log");
    let listing_file = root.join("listing.json");
    std::fs::write(&listing_file, listing).unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\nif [ \"$*\" = 'plugin marketplace list --json' ]; then /bin/cat '{}'; fi\nexit {exit_code}\n",
        log.display(),
        listing_file.display()
    );
    std::fs::write(bin.join("claude"), script).unwrap();
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    (home, bin)
}

fn run_setup_cli(
    state_dir: &std::path::Path,
    home: &std::path::Path,
    path: &std::path::Path,
    args: &[&str],
    cwd: &std::path::Path,
) -> support::CliOutcome {
    let output = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .arg("setup")
        .args(args)
        .current_dir(cwd)
        .env("SHIIBAR_CC_STATE_DIR", state_dir)
        .env("HOME", home)
        .env("PATH", path)
        .output()
        .expect("spawn shiibar-cc setup");
    support::CliOutcome {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

const LISTED_GITHUB: &str =
    r#"[{"name":"shiibar-cc","source":"github","repo":"bufferings/shiibar-cc"}]"#;

#[test]
fn setup_updates_an_enabled_plugin_without_a_daemon() {
    let dir = tempdir();
    let (home, bin) = fake_claude_env(dir.path(), 0, LISTED_GITHUB);
    std::fs::write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#,
    )
    .unwrap();
    let out = run_setup_cli(&dir.path().join("state"), &home, &bin, &[], dir.path());
    assert_eq!(out.code, 0, "{}", out.stderr);
    // The listing is read, not shown.
    assert!(out.stdout.is_empty(), "{}", out.stdout);
    let log = std::fs::read_to_string(dir.path().join("claude.log")).unwrap();
    assert_eq!(
        log,
        "plugin marketplace list --json\nplugin marketplace update shiibar-cc\nplugin update shiibar-cc@shiibar-cc\n"
    );
}

#[test]
fn setup_with_a_relative_directory_registers_it_by_absolute_path() {
    let dir = tempdir();
    let (home, bin) = fake_claude_env(dir.path(), 0, LISTED_GITHUB);
    std::fs::write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#,
    )
    .unwrap();
    let checkout = dir.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    let out = run_setup_cli(
        &dir.path().join("state"),
        &home,
        &bin,
        &["--marketplace", "checkout"],
        dir.path(),
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    let log = std::fs::read_to_string(dir.path().join("claude.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 4, "{log}");
    assert_eq!(lines[0], "plugin marketplace list --json");
    assert_eq!(lines[1], "plugin marketplace remove shiibar-cc");
    // The child's cwd may be reported through a symlinked temp dir, so
    // compare canonicalized paths.
    let added = lines[2]
        .strip_prefix("plugin marketplace add ")
        .unwrap_or_else(|| panic!("{log}"));
    assert!(std::path::Path::new(added).is_absolute(), "{log}");
    assert_eq!(
        std::fs::canonicalize(added).unwrap(),
        std::fs::canonicalize(&checkout).unwrap()
    );
    assert_eq!(lines[3], "plugin install shiibar-cc@shiibar-cc");
}

#[test]
fn setup_rejects_unknown_arguments_and_a_missing_value() {
    let dir = tempdir();
    let (home, bin) = fake_claude_env(dir.path(), 0, LISTED_GITHUB);
    for args in [&["--marketplace"][..], &["--force"]] {
        let out = run_setup_cli(&dir.path().join("state"), &home, &bin, args, dir.path());
        assert_eq!(out.code, 1, "{args:?}");
        assert!(
            out.stderr
                .contains("usage: shiibar-cc setup [--marketplace <source>]"),
            "{args:?}: {}",
            out.stderr
        );
    }
    assert!(!dir.path().join("claude.log").exists());
}

#[test]
fn setup_stops_at_the_first_failing_claude_command() {
    let dir = tempdir();
    let (home, bin) = fake_claude_env(dir.path(), 1, "[]");
    let out = run_setup_cli(&dir.path().join("state"), &home, &bin, &[], dir.path());
    assert_eq!(out.code, 1);
    let log = std::fs::read_to_string(dir.path().join("claude.log")).unwrap();
    assert_eq!(log, "plugin marketplace list --json\n");
    assert!(out.stderr.contains("failed"), "{}", out.stderr);
}

#[test]
fn setup_without_claude_exits_1_with_its_own_message_not_the_daemon_one() {
    let dir = tempdir();
    let (home, _bin) = fake_claude_env(dir.path(), 0, "[]");
    let empty = dir.path().join("empty-bin");
    std::fs::create_dir_all(&empty).unwrap();
    let out = run_setup_cli(&dir.path().join("state"), &home, &empty, &[], dir.path());
    assert_eq!(out.code, 1);
    assert!(
        out.stderr
            .contains("Claude Code CLI (claude) was not found"),
        "{}",
        out.stderr
    );
    assert!(!out.stderr.contains(DAEMON_NOT_RUNNING), "{}", out.stderr);
}
