//! `wait` integration tests against a real (in-process) shiibar-ccd, per the
//! M2 task brief: "already waiting resolves immediately / waits for
//! appearance then resolves / timeout / target disappears" — the four
//! `WaitOutcome` branches. Exit-code mapping (124/2)
//! is shiibar-cc's job and is tested there; here we assert the
//! `WaitOutcome` shiibar-cc-client hands back.

mod support;

use shiibar_cc_client::selector::Selector;
use shiibar_cc_client::wait::{WaitOutcome, wait};
use shiibar_cc_proto::{HookEvent, Status};
use std::time::Duration;
use support::{TestDaemon, iterm_hook_request};

#[test]
fn matches_immediately_when_already_in_the_wanted_status() {
    let daemon = TestDaemon::start();

    let mut payload = iterm_hook_request(HookEvent::Notification, "target-1", "/proj/a", 1);
    payload.payload["notification_type"] = serde_json::json!("permission_prompt");
    payload.payload["message"] = serde_json::json!("Bash: rm -rf /");
    daemon.hook(payload); // unregistered + Notification(permission_prompt) => registered waiting

    // Give the hook request a moment to be processed before we open the
    // subscribe connection (otherwise the snapshot could beat it — not a
    // synchronization requirement, just avoids test flakiness since a hook
    // request has no response to await).
    std::thread::sleep(Duration::from_millis(50));

    let selector = Selector::parse("iterm2:target-1", "/irrelevant");
    let outcome = wait(
        &daemon.sock_path,
        &selector,
        Status::Waiting,
        Some(Duration::from_secs(5)),
    )
    .unwrap();
    match outcome {
        WaitOutcome::Matched(agent) => {
            assert_eq!(agent.target, "iterm2:target-1");
            assert_eq!(agent.status, Status::Waiting);
        }
        other => panic!("expected Matched, got {other:?}"),
    }

    daemon.shutdown();
}

#[test]
fn matches_after_the_agent_appears_and_reaches_the_wanted_status() {
    let daemon = TestDaemon::start();
    // Nothing registered yet: `wait` must resolve dynamically once the
    // target shows up in a status_changed event, not just the snapshot.
    let selector = Selector::parse("iterm2:target-2", "/irrelevant");

    let wait_thread = std::thread::spawn({
        let sock_path = daemon.sock_path.clone();
        move || {
            wait(
                &sock_path,
                &selector,
                Status::Waiting,
                Some(Duration::from_secs(5)),
            )
        }
    });

    // Let `wait` open its subscribe connection and read the (empty)
    // snapshot before the agent appears.
    std::thread::sleep(Duration::from_millis(100));

    let mut payload = iterm_hook_request(HookEvent::Notification, "target-2", "/proj/b", 1);
    payload.payload["notification_type"] = serde_json::json!("agent_needs_input");
    payload.payload["message"] = serde_json::json!("needs input");
    daemon.hook(payload);

    let outcome = wait_thread.join().unwrap().unwrap();
    match outcome {
        WaitOutcome::Matched(agent) => assert_eq!(agent.target, "iterm2:target-2"),
        other => panic!("expected Matched, got {other:?}"),
    }

    daemon.shutdown();
}

#[test]
fn times_out_when_the_status_never_arrives() {
    let daemon = TestDaemon::start();
    let selector = Selector::parse("iterm2:target-3", "/irrelevant");

    let outcome = wait(
        &daemon.sock_path,
        &selector,
        Status::Idle,
        Some(Duration::from_millis(200)),
    )
    .unwrap();
    assert_eq!(outcome, WaitOutcome::TimedOut);

    daemon.shutdown();
}

#[test]
fn returns_removed_when_the_tracked_agent_is_removed_while_waiting() {
    let daemon = TestDaemon::start();

    let mut payload = iterm_hook_request(HookEvent::SessionStart, "target-4", "/proj/d", 1);
    payload.payload["source"] = serde_json::json!("startup");
    daemon.hook(payload); // registers idle
    std::thread::sleep(Duration::from_millis(50));

    // Wait for a status the entry never reaches (it stays idle until
    // removed), so the removal — not an immediate match — is what resolves
    // this `wait`.
    let selector = Selector::parse("iterm2:target-4", "/irrelevant");
    let wait_thread = std::thread::spawn({
        let sock_path = daemon.sock_path.clone();
        move || {
            wait(
                &sock_path,
                &selector,
                Status::Waiting,
                Some(Duration::from_secs(5)),
            )
        }
    });

    std::thread::sleep(Duration::from_millis(100));
    daemon.remove("iterm2:target-4");

    let outcome = wait_thread.join().unwrap().unwrap();
    assert_eq!(outcome, WaitOutcome::Removed);

    daemon.shutdown();
}
