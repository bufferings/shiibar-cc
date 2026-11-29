//! The `exclude_pid` of the `subscribe` request (DESIGN.md §4.2, §4.4): a
//! connection with it is not sent the entry whose pid equals it — neither
//! in the snapshot's `agents` nor as `status_changed` / `agent_removed`
//! (a rekey included) — while other entries' events, `reconcile_status`
//! and `marks_changed` still arrive. A connection without it gets
//! everything, and an entry whose pid is unknown is not left out.

mod support;

use shiibar_cc_proto::{
    AckResponse, HookEvent, ReconcileResponse, ReconcileSession, RemovalReason, Request, Status,
    SubscribeEvent,
};
use shiibar_ccd::clock::SystemClock;
use shiibar_ccd::gather::GatherResult;
use std::path::Path;
use std::sync::Arc;
use support::{SubscribeCursor, TestDaemon, hook_request, iterm_env, load_fixture};

/// The pid of the `claude` process running the subscribing session.
const SELF_PID: u32 = 100;
const OTHER_PID: u32 = 200;
const SELF_TARGET: &str = "iterm2:SELF";
const OTHER_TARGET: &str = "iterm2:OTHER";

fn session(target: &str, status: Status, pid: u32) -> ReconcileSession {
    ReconcileSession {
        target: target.into(),
        session_id: format!("sess-{pid}"),
        cwd: format!("/proj/{pid}"),
        status,
        waiting_for: None,
        pid: Some(pid),
        update_only: false,
    }
}

fn snapshot_targets(event: SubscribeEvent) -> Vec<String> {
    match event {
        SubscribeEvent::Snapshot { agents, .. } => {
            let mut targets: Vec<String> = agents.into_iter().map(|a| a.target).collect();
            targets.sort();
            targets
        }
        other => panic!("expected the snapshot, got {other:?}"),
    }
}

fn status_changed_target(event: &SubscribeEvent) -> Option<&str> {
    match event {
        SubscribeEvent::StatusChanged { agent } => Some(agent.target.as_str()),
        _ => None,
    }
}

fn assert_status_changed(event: SubscribeEvent, target: &str) {
    assert_eq!(status_changed_target(&event), Some(target), "expected status_changed({target}), got {event:?}");
}

fn assert_removed(event: SubscribeEvent, expected_target: &str, expected_reason: RemovalReason) {
    match event {
        SubscribeEvent::AgentRemoved { target, reason, .. } => {
            assert_eq!(target, expected_target);
            assert_eq!(reason, expected_reason);
        }
        other => panic!("expected agent_removed({expected_target}), got {other:?}"),
    }
}

async fn remove(daemon: &TestDaemon, target: &str) {
    let ack: AckResponse = daemon.request(&Request::Remove { target: target.into() }).await.unwrap();
    assert!(ack.ok);
}

/// One transcript in the stand-in `~/.claude/projects`, so `star` has a
/// conversation to mark.
fn write_transcript(claude_dir: &Path, session_id: &str) {
    let dir = claude_dir.join("projects/-Users-example-project");
    std::fs::create_dir_all(&dir).unwrap();
    let line = format!(
        r#"{{"type":"user","uuid":"u1","parentUuid":null,"isSidechain":false,"cwd":"/Users/example/project","message":{{"role":"user","content":"question for {session_id}"}}}}"#
    );
    std::fs::write(dir.join(format!("{session_id}.jsonl")), line).unwrap();
}

#[tokio::test]
async fn the_excluded_entry_is_left_out_and_everything_else_still_arrives() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    daemon
        .reconcile(true, vec![session(SELF_TARGET, Status::Idle, SELF_PID), session(OTHER_TARGET, Status::Idle, OTHER_PID)])
        .await;

    let mut excluded = daemon.subscribe_with(Some(SELF_PID)).await;
    let mut plain = daemon.subscribe().await;
    assert_eq!(snapshot_targets(excluded.next_event().await), vec![OTHER_TARGET]);
    assert_eq!(snapshot_targets(plain.next_event().await), vec![OTHER_TARGET, SELF_TARGET]);

    // Both entries change, and the round's outcome changes too, so the
    // round sends status_changed for each and then reconcile_status.
    daemon.gatherer.set_next(GatherResult {
        complete: false,
        sessions: vec![session(SELF_TARGET, Status::Working, SELF_PID), session(OTHER_TARGET, Status::Waiting, OTHER_PID)],
        permission_denied: vec!["iterm2".into()],
        error: None,
    });
    let resp: ReconcileResponse = daemon.request(&Request::Reconcile).await.unwrap();
    assert!(resp.ok);
    assert_status_changed(excluded.next_any_event().await, OTHER_TARGET);
    assert!(matches!(excluded.next_any_event().await, SubscribeEvent::ReconcileStatus { .. }));
    assert_status_changed(plain.next_any_event().await, SELF_TARGET);
    assert_status_changed(plain.next_any_event().await, OTHER_TARGET);
    assert!(matches!(plain.next_any_event().await, SubscribeEvent::ReconcileStatus { .. }));

    write_transcript(&daemon.claude_dir, "conv");
    let ack: serde_json::Value = daemon
        .request(&Request::Star { session_id: "conv".into(), position: None })
        .await
        .unwrap();
    assert_eq!(ack, serde_json::json!({"ok": true}));
    for sub in [&mut excluded, &mut plain] {
        assert!(matches!(sub.next_event().await, SubscribeEvent::MarksChanged { .. }));
    }

    remove(&daemon, SELF_TARGET).await;
    remove(&daemon, OTHER_TARGET).await;
    // The excluded connection's next event is the other entry's removal:
    // the removal of its own entry was not sent.
    assert_removed(excluded.next_event().await, OTHER_TARGET, RemovalReason::Remove);
    assert_removed(plain.next_event().await, SELF_TARGET, RemovalReason::Remove);
    assert_removed(plain.next_event().await, OTHER_TARGET, RemovalReason::Remove);

    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_rekey_of_the_excluded_entry_sends_neither_the_removal_nor_the_new_target() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    let before = session("process:100", Status::Idle, SELF_PID);
    let other = session(OTHER_TARGET, Status::Idle, OTHER_PID);
    daemon.reconcile(true, vec![before.clone(), other.clone()]).await;

    let mut excluded = daemon.subscribe_with(Some(SELF_PID)).await;
    let mut plain = daemon.subscribe().await;
    assert_eq!(snapshot_targets(excluded.next_event().await), vec![OTHER_TARGET]);
    assert_eq!(snapshot_targets(plain.next_event().await), vec![OTHER_TARGET, "process:100"]);

    // The same pid now under a terminal target: a rekey (§3.6).
    let moved = ReconcileSession { target: SELF_TARGET.into(), ..before };
    daemon.reconcile(true, vec![moved, other]).await;
    remove(&daemon, OTHER_TARGET).await;

    assert_removed(excluded.next_event().await, OTHER_TARGET, RemovalReason::Remove);
    assert_removed(plain.next_event().await, "process:100", RemovalReason::Rekey);
    assert_status_changed(plain.next_event().await, SELF_TARGET);
    assert_removed(plain.next_event().await, OTHER_TARGET, RemovalReason::Remove);

    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn an_entry_with_an_unknown_pid_is_not_left_out_until_a_report_sets_it() {
    let dir = tempfile::tempdir().unwrap();
    let start = load_fixture("session_start_startup.json");
    let mut other_start = start.clone();
    other_start["session_id"] = "s-other".into();
    let self_env = iterm_env("w0t0p0:SELF");
    let other_env = iterm_env("w0t0p0:OTHER");
    {
        let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
        let mut sub = daemon.subscribe().await;
        assert!(matches!(sub.next_event().await, SubscribeEvent::Snapshot { .. }));
        daemon
            .hook(hook_request(HookEvent::SessionStart, start, self_env.clone(), Some((SELF_PID, "/dev/ttys001")), 1))
            .await;
        daemon
            .hook(hook_request(HookEvent::SessionStart, other_start, other_env.clone(), Some((OTHER_PID, "/dev/ttys002")), 1))
            .await;
        // Both registrations observed, so state.json holds them.
        for _ in 0..2 {
            assert!(matches!(sub.next_event().await, SubscribeEvent::StatusChanged { .. }));
        }
        daemon.shutdown_and_join().await;
    }

    // Every entry restored from state.json has an unknown pid (§3.6).
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    let mut excluded: SubscribeCursor = daemon.subscribe_with(Some(SELF_PID)).await;
    assert_eq!(snapshot_targets(excluded.next_event().await), vec![OTHER_TARGET, SELF_TARGET]);

    // The session's next report sets the pid before its status_changed is
    // sent, so that event is already left out.
    let prompt = load_fixture("user_prompt_submit.json");
    daemon
        .hook(hook_request(HookEvent::UserPromptSubmit, prompt.clone(), self_env, Some((SELF_PID, "/dev/ttys001")), 2))
        .await;
    let mut other_prompt = prompt;
    other_prompt["session_id"] = "s-other".into();
    daemon
        .hook(hook_request(HookEvent::UserPromptSubmit, other_prompt, other_env, Some((OTHER_PID, "/dev/ttys002")), 2))
        .await;
    assert_status_changed(excluded.next_event().await, OTHER_TARGET);

    daemon.shutdown_and_join().await;
}
