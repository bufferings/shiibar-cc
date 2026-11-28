//! Fixtures replay test: feed the real captured hook JSON fixtures as
//! `hook` requests (the hook JSON, the environment and the ancestor walk's
//! pid and tty, as `shiibar-cc-hook` sends them — §4.2) into a real
//! in-process daemon, and assert the `subscribe` output sequence
//! (snapshot -> change events) matches what DESIGN.md §3.4 says should
//! happen. Ordering is synchronized purely by reading the subscribe stream —
//! no sleeping.
//!
//! `$ITERM_SESSION_ID` is never part of the hook JSON; it is an environment
//! variable the hook sends separately in `env` (§4.1). This harness supplies
//! it the same way, exercising the daemon's `wNtNpN:UUID` -> bare-UUID
//! target rule (§2/§4.1).

mod support;

use shiibar_cc_proto::{HookEnv, HookRequest, HookEvent, RemovalReason, Status, SubscribeEvent};
use shiibar_ccd::clock::SystemClock;
use std::sync::Arc;
use support::{hook_request, load_fixture, TestDaemon};

const TARGET: &str = "iterm2:11111111-1111-1111-1111-111111111111";
const ITERM_SESSION_ID: &str = "w0t0p0:11111111-1111-1111-1111-111111111111";

fn iterm_env() -> HookEnv {
    support::iterm_env(ITERM_SESSION_ID)
}

/// The `claude` process the report's ancestor walk is assumed to have found.
///
/// The fixtures were captured from several separate sessions, each run by
/// its own `claude` process, so each distinct `session_id` gets its own pid.
/// One shared pid would make every report with a different `session_id`
/// look like a nested session's report, which the daemon ignores (§3.6
/// "nested sessions").
fn hook_process(session_id: &str) -> (u32, &'static str) {
    let pid = 4000 + session_id.bytes().map(u32::from).sum::<u32>();
    (pid, "/dev/ttys000")
}

#[tokio::test]
async fn fixtures_replay_matches_expected_subscribe_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;

    let mut sub = daemon.subscribe().await;
    // Initial snapshot: nothing registered yet.
    match sub.next_event().await {
        SubscribeEvent::Snapshot { agents, .. } => assert!(agents.is_empty()),
        other => panic!("expected empty snapshot, got {other:?}"),
    }

    // 1. SessionStart(startup) -> registers idle.
    send(&daemon, "session_start_startup.json", HookEvent::SessionStart).await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.target, TARGET);
            assert_eq!(agent.status, Status::Idle);
            assert!(!agent.unreviewed);
        }
        other => panic!("expected status_changed(idle), got {other:?}"),
    }

    // 2. UserPromptSubmit -> idle -> working, task set (the real captured
    //    prompt, translated to English in the fixture — fixtures/README.md).
    send(&daemon, "user_prompt_submit.json", HookEvent::UserPromptSubmit).await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.status, Status::Working);
            assert_eq!(
                agent.task.as_deref(),
                Some("Show me this project's file list with ls")
            );
        }
        other => panic!("expected status_changed(working), got {other:?}"),
    }

    // 3. Notification(permission_prompt) -> working -> waiting, message set,
    //    unreviewed raised.
    send(
        &daemon,
        "notification_permission_prompt.json",
        HookEvent::Notification,
    )
    .await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.status, Status::Waiting);
            assert_eq!(agent.message.as_deref(), Some("Claude needs your permission"));
            assert!(agent.unreviewed);
        }
        other => panic!("expected status_changed(waiting), got {other:?}"),
    }

    // 4. PostToolUse -> waiting -> working (release), message cleared,
    //    unreviewed lowered.
    send(&daemon, "post_tool_use.json", HookEvent::PostToolUse).await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.status, Status::Working);
            assert_eq!(agent.message, None);
            assert!(!agent.unreviewed);
        }
        other => panic!("expected status_changed(working), got {other:?}"),
    }

    // 5. Stop(no background_tasks) -> working -> idle, unreviewed raised
    //    (§3.4: completion; `done` no longer exists in the respec'd model).
    send(&daemon, "stop_no_background_tasks.json", HookEvent::Stop).await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.status, Status::Idle);
            assert!(agent.unreviewed);
        }
        other => panic!("expected status_changed(idle), got {other:?}"),
    }

    // 6-7. The real `/clear` flow, as captured: a SessionEnd with reason
    //    "clear" ends the old session (removal, reason session_end on the
    //    wire — §4.2 doesn't distinguish why the hook fired), then a
    //    SessionStart(clear) immediately re-registers the same pane as a
    //    fresh idle entry with the flag down (§3.4).
    send(&daemon, "session_end_clear.json", HookEvent::SessionEnd).await;
    match sub.next_event().await {
        SubscribeEvent::AgentRemoved { target, reason, .. } => {
            assert_eq!(target, TARGET);
            assert_eq!(reason, RemovalReason::SessionEnd);
        }
        other => panic!("expected agent_removed, got {other:?}"),
    }
    send(&daemon, "session_start_clear.json", HookEvent::SessionStart).await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.target, TARGET);
            assert_eq!(agent.status, Status::Idle);
            assert!(!agent.unreviewed);
        }
        other => panic!("expected status_changed(idle) after /clear restart, got {other:?}"),
    }

    // 8. SessionEnd (reason "other" — pane closed) -> removed, reason
    //    session_end (§4.2: the app must not sweep a not-yet-reviewed
    //    completion toast for this reason).
    send(&daemon, "session_end.json", HookEvent::SessionEnd).await;
    match sub.next_event().await {
        SubscribeEvent::AgentRemoved { target, reason, .. } => {
            assert_eq!(target, TARGET);
            assert_eq!(reason, RemovalReason::SessionEnd);
        }
        other => panic!("expected agent_removed, got {other:?}"),
    }

    daemon.shutdown_and_join().await;
}

/// The MCP-elicitation and prompt_input_exit captures (fixtures/README.md),
/// replayed against §3.4: an `elicitation_dialog` notification is
/// waiting-inducing (same bucket as `permission_prompt`), the
/// `elicitation_response` notifications are ignored (status/flag columns
/// untouched), and a `prompt_input_exit` SessionEnd removes the entry like
/// any other SessionEnd.
#[tokio::test]
async fn elicitation_and_prompt_input_exit_fixtures_replay() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;

    let mut sub = daemon.subscribe().await;
    match sub.next_event().await {
        SubscribeEvent::Snapshot { agents, .. } => assert!(agents.is_empty()),
        other => panic!("expected empty snapshot, got {other:?}"),
    }

    // 1. SessionStart(startup) -> registers idle (a registered entry for the
    //    elicitation transitions below to act on).
    send(&daemon, "session_start_startup.json", HookEvent::SessionStart).await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.target, TARGET);
            assert_eq!(agent.status, Status::Idle);
            assert!(!agent.unreviewed);
        }
        other => panic!("expected status_changed(idle), got {other:?}"),
    }

    // 2. Notification(elicitation_dialog) -> waiting, message set, unreviewed
    //    raised — the same waiting-inducing bucket as permission_prompt
    //    (§3.4; transitions.rs `apply_notification`).
    send(
        &daemon,
        "notification_elicitation_dialog.json",
        HookEvent::Notification,
    )
    .await;
    match sub.next_event().await {
        SubscribeEvent::StatusChanged { agent } => {
            assert_eq!(agent.status, Status::Waiting);
            assert_eq!(agent.message.as_deref(), Some("Claude Code needs your input"));
            assert!(agent.unreviewed);
        }
        other => panic!("expected status_changed(waiting), got {other:?}"),
    }

    // 3-4. Notification(elicitation_response accept / cancel) are ignored for
    //    the status and flag columns (§3.4 ignored family): status stays
    //    waiting, the flag stays raised, and the waiting message is NOT
    //    overwritten. The report still refreshes common attributes
    //    (session_id / cwd / last_seen, §3.6); each of these captured
    //    fixtures carries a session_id that differs from the current entry's,
    //    so the daemon re-broadcasts the (unchanged) status — which is what
    //    lets us read a deterministic event here and assert the columns are
    //    untouched.
    for fixture in [
        "notification_elicitation_response_accept.json",
        "notification_elicitation_response_cancel.json",
    ] {
        send(&daemon, fixture, HookEvent::Notification).await;
        match sub.next_event().await {
            SubscribeEvent::StatusChanged { agent } => {
                assert_eq!(agent.status, Status::Waiting, "{fixture}: status untouched");
                assert!(agent.unreviewed, "{fixture}: flag untouched");
                assert_eq!(
                    agent.message.as_deref(),
                    Some("Claude Code needs your input"),
                    "{fixture}: an ignored notification must not overwrite the waiting message"
                );
            }
            other => panic!("{fixture}: expected status_changed, got {other:?}"),
        }
    }

    // 5. SessionEnd(prompt_input_exit) -> removed. SessionEnd deletes a
    //    registered entry regardless of `reason` (transitions.rs
    //    `apply_session_end` never inspects it), and §4.2 puts reason
    //    session_end on the wire.
    send(
        &daemon,
        "session_end_prompt_input_exit.json",
        HookEvent::SessionEnd,
    )
    .await;
    match sub.next_event().await {
        SubscribeEvent::AgentRemoved { target, reason, .. } => {
            assert_eq!(target, TARGET);
            assert_eq!(reason, RemovalReason::SessionEnd);
        }
        other => panic!("expected agent_removed, got {other:?}"),
    }

    daemon.shutdown_and_join().await;
}

/// Send one fixture as `shiibar-cc-hook` would: without `tool_input` and
/// `tool_response` (§4.1).
async fn send(daemon: &TestDaemon, fixture: &str, event: HookEvent) {
    let mut raw = load_fixture(fixture);
    HookRequest::omit_unused_payload_fields(&mut raw);
    let session_id = raw["session_id"].as_str().expect("fixture has a session_id");
    let walk = hook_process(session_id);
    daemon.hook(hook_request(event, raw, iterm_env(), Some(walk), 1_700_000_000)).await;
}
