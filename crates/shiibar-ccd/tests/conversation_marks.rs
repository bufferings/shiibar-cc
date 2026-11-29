//! The starred and archived lists over the socket (DESIGN.md §4.2, §4.6):
//! `marks` / `star` / `unstar` / `archive` / `unarchive`,
//! the `marks` of the `subscribe` snapshot and the `marks_changed` event,
//! the archive auto-release, the drop of conversations that left the index,
//! and `conversation-marks.json` in the temp state dir.

mod support;

use shiibar_cc_proto::{
    AckResponse, ConversationsSearchResponse, HookEvent, Marks, MarksResponse, Request,
    StarEdge, StarPosition, SubscribeEvent,
};
use shiibar_ccd::clock::SystemClock;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};
use support::{SubscribeCursor, TestDaemon, hook_request};

fn write_transcript(claude_dir: &Path, session_id: &str, modified_secs: u64) {
    let dir = claude_dir.join("projects/-Users-example-project");
    std::fs::create_dir_all(&dir).unwrap();
    let line = format!(
        r#"{{"type":"user","uuid":"u1","parentUuid":null,"isSidechain":false,"cwd":"/Users/example/project","message":{{"role":"user","content":"question for {session_id}"}}}}"#
    );
    let path = dir.join(format!("{session_id}.jsonl"));
    std::fs::write(&path, line).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(modified_secs)).unwrap();
}

fn remove_transcript(claude_dir: &Path, session_id: &str) {
    std::fs::remove_file(claude_dir.join(format!("projects/-Users-example-project/{session_id}.jsonl"))).unwrap();
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn marks(starred: &[&str], archived: &[&str]) -> Marks {
    Marks {
        starred: ids(starred),
        archived: ids(archived),
    }
}

fn star(session_id: &str, position: Option<StarPosition>) -> Request {
    Request::Star {
        session_id: session_id.to_string(),
        position,
    }
}

fn before(id: &str) -> Option<StarPosition> {
    Some(StarPosition::Before { before: id.to_string() })
}

async fn send(daemon: &TestDaemon, req: Request) -> serde_json::Value {
    daemon.request(&req).await.expect("response")
}

async fn current(daemon: &TestDaemon) -> Marks {
    let resp: MarksResponse = daemon.request(&Request::Marks).await.unwrap();
    assert!(resp.ok);
    resp.marks
}

/// The next `marks_changed` on `sub`, as `Marks`.
async fn next_marks_changed(sub: &mut SubscribeCursor) -> Marks {
    match sub.next_event().await {
        SubscribeEvent::MarksChanged { starred, archived } => Marks { starred, archived },
        other => panic!("expected marks_changed, got {other:?}"),
    }
}

async fn subscribed(daemon: &TestDaemon) -> (SubscribeCursor, Marks) {
    let mut sub = daemon.subscribe().await;
    match sub.next_event().await {
        SubscribeEvent::Snapshot { marks, .. } => (sub, marks),
        other => panic!("expected the snapshot, got {other:?}"),
    }
}

/// A daemon with the conversations `a`..`e` in its index (newest first).
async fn daemon_with_conversations(dir: &Path) -> TestDaemon {
    let daemon = TestDaemon::start(dir, Arc::new(SystemClock)).await;
    for (i, id) in ["e", "d", "c", "b", "a"].iter().enumerate() {
        write_transcript(&daemon.claude_dir, id, 1_000 + i as u64);
    }
    daemon
}

fn read_marks_file(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("conversation-marks.json")).unwrap()).unwrap()
}

#[tokio::test]
async fn star_adds_at_the_position_and_moves_a_starred_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    let (mut sub, snapshot) = subscribed(&daemon).await;
    assert_eq!(snapshot, Marks::default());

    assert_eq!(send(&daemon, star("a", None)).await, serde_json::json!({"ok": true}));
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["a"], &[]));
    send(&daemon, star("b", Some(StarPosition::Edge(StarEdge::Bottom)))).await;
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["a", "b"], &[]));
    send(&daemon, star("c", Some(StarPosition::Edge(StarEdge::Top)))).await;
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["c", "a", "b"], &[]));
    send(&daemon, star("d", before("a"))).await;
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["c", "d", "a", "b"], &[]));
    // Starred already: only the position changes.
    send(&daemon, star("b", before("c"))).await;
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["b", "c", "d", "a"], &[]));

    assert_eq!(current(&daemon).await, marks(&["b", "c", "d", "a"], &[]));
    assert_eq!(read_marks_file(dir.path()), serde_json::json!({"starred": ["b", "c", "d", "a"], "archived": []}));
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_request_that_changes_no_order_is_neither_saved_nor_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    send(&daemon, star("a", None)).await;
    send(&daemon, star("b", None)).await;
    let (mut sub, snapshot) = subscribed(&daemon).await;
    assert_eq!(snapshot, marks(&["a", "b"], &[]));
    let saved_at = std::fs::metadata(dir.path().join("conversation-marks.json")).unwrap().modified().unwrap();

    for req in [
        star("a", Some(StarPosition::Edge(StarEdge::Top))),
        star("b", None),
        star("a", before("b")),
        Request::Unstar { session_id: "c".into() },
        Request::Unarchive { session_id: "c".into() },
    ] {
        assert_eq!(send(&daemon, req).await, serde_json::json!({"ok": true}));
    }
    let modified = || std::fs::metadata(dir.path().join("conversation-marks.json")).unwrap().modified().unwrap();
    assert_eq!(modified(), saved_at, "a request that changes nothing does not write the file");
    send(&daemon, Request::Archive { session_id: "c".into() }).await;
    // The first event after the no-op requests is the archive's.
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["a", "b"], &["c"]));
    assert_eq!(send(&daemon, Request::Archive { session_id: "c".into() }).await, serde_json::json!({"ok": true}));
    send(&daemon, Request::Unstar { session_id: "a".into() }).await;
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["b"], &["c"]));
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn archive_puts_the_conversation_first_and_removes_its_star() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    send(&daemon, star("a", None)).await;
    send(&daemon, star("b", None)).await;
    send(&daemon, Request::Archive { session_id: "c".into() }).await;
    send(&daemon, Request::Archive { session_id: "a".into() }).await;
    assert_eq!(current(&daemon).await, marks(&["b"], &["a", "c"]));
    // Unarchive does not bring the star back.
    send(&daemon, Request::Unarchive { session_id: "a".into() }).await;
    assert_eq!(current(&daemon).await, marks(&["b"], &["c"]));
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn the_three_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    send(&daemon, star("a", None)).await;
    send(&daemon, Request::Archive { session_id: "b".into() }).await;
    let refused = |reason: &str| serde_json::json!({"ok": false, "error": reason});

    // not_found: a session id not in the index, and a `before` that is not
    // in the index or not starred.
    assert_eq!(send(&daemon, star("nope", None)).await, refused("not_found"));
    assert_eq!(send(&daemon, Request::Archive { session_id: "nope".into() }).await, refused("not_found"));
    assert_eq!(send(&daemon, star("c", before("nope"))).await, refused("not_found"));
    assert_eq!(send(&daemon, star("c", before("d"))).await, refused("not_found"));
    // archived: star of an archived conversation.
    assert_eq!(send(&daemon, star("b", None)).await, refused("archived"));

    // live: an entry has the session id.
    let payload = serde_json::json!({
        "session_id": "c", "cwd": "/Users/example/project", "hook_event_name": "SessionStart", "source": "startup"
    });
    daemon
        .hook(hook_request(
            HookEvent::SessionStart,
            payload,
            support::iterm_env("w0t0p0:11111111-1111-1111-1111-111111111111"),
            Some((4242, "/dev/ttys000")),
            1,
        ))
        .await;
    let list: shiibar_cc_proto::ListResponse = daemon.request(&Request::List).await.unwrap();
    assert_eq!(list.agents.len(), 1);
    assert_eq!(send(&daemon, Request::Archive { session_id: "c".into() }).await, refused("live"));

    // live: the index reports the conversation live (no entry).
    std::fs::write(daemon.claude_dir.join("sessions/5151.json"), r#"{"pid":5151,"sessionId":"d"}"#).unwrap();
    daemon.probe.live.store(true, Ordering::SeqCst);
    assert_eq!(send(&daemon, Request::Archive { session_id: "d".into() }).await, refused("live"));

    // Nothing changed.
    assert_eq!(current(&daemon).await, marks(&["a"], &["b"]));
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_conversation_that_becomes_an_entry_leaves_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    send(&daemon, Request::Archive { session_id: "a".into() }).await;
    send(&daemon, Request::Archive { session_id: "b".into() }).await;
    let (mut sub, _) = subscribed(&daemon).await;

    let payload = serde_json::json!({
        "session_id": "a", "cwd": "/Users/example/project", "hook_event_name": "SessionStart", "source": "resume"
    });
    daemon
        .hook(hook_request(
            HookEvent::SessionStart,
            payload,
            support::iterm_env("w0t0p0:11111111-1111-1111-1111-111111111111"),
            Some((4242, "/dev/ttys000")),
            1,
        ))
        .await;
    assert!(matches!(sub.next_event().await, SubscribeEvent::StatusChanged { .. }));
    assert_eq!(next_marks_changed(&mut sub).await, marks(&[], &["b"]));
    daemon.shutdown_and_join().await;
}

/// The catch-ups after which the daemon releases live conversations from
/// the archive (§4.2 "Archive auto-release").
#[derive(Debug, Clone, Copy)]
enum CatchUp {
    Search,
    Index,
    Warming,
    MarkRequest,
}

/// `a` and `b` archived, `b` live in the index only (no entry), then one
/// catch-up: `b` leaves the archive, whatever the catch-up was.
async fn release_after(catch_up: CatchUp) {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    send(&daemon, Request::Archive { session_id: "a".into() }).await;
    send(&daemon, Request::Archive { session_id: "b".into() }).await;
    let (mut sub, _) = subscribed(&daemon).await;

    std::fs::write(daemon.claude_dir.join("sessions/5151.json"), r#"{"pid":5151,"sessionId":"b"}"#).unwrap();
    daemon.probe.live.store(true, Ordering::SeqCst);
    match catch_up {
        CatchUp::Search => {
            // The query matches neither: the live judgement covers the
            // whole index.
            let resp: ConversationsSearchResponse =
                daemon.request(&Request::ConversationsSearch { query: "no match here".into() }).await.unwrap();
            assert!(resp.conversations.is_empty());
        }
        CatchUp::Index => {
            let events = daemon.request_lines(&Request::ConversationsIndex).await;
            assert_eq!(events.last().unwrap()["event"], "done");
        }
        CatchUp::Warming => {
            daemon
                .conversations
                .start_warming(daemon.sleeper.clone(), Arc::new(tokio::sync::Notify::new()));
        }
        CatchUp::MarkRequest => {
            // A star of another conversation: its catch-up releases `b`,
            // and the star is broadcast with it.
            send(&daemon, star("c", None)).await;
            assert_eq!(next_marks_changed(&mut sub).await, marks(&["c"], &["a"]), "{catch_up:?}");
            daemon.shutdown_and_join().await;
            return;
        }
    }
    assert_eq!(next_marks_changed(&mut sub).await, marks(&[], &["a"]), "{catch_up:?}");
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn the_search_catch_up_releases_a_live_conversation_from_the_archive() {
    release_after(CatchUp::Search).await;
}

#[tokio::test]
async fn the_index_catch_up_releases_a_live_conversation_from_the_archive() {
    release_after(CatchUp::Index).await;
}

#[tokio::test]
async fn the_warming_releases_a_live_conversation_from_the_archive() {
    release_after(CatchUp::Warming).await;
}

#[tokio::test]
async fn a_mark_requests_catch_up_releases_a_live_conversation_from_the_archive() {
    release_after(CatchUp::MarkRequest).await;
}

#[tokio::test]
async fn conversations_that_left_the_index_are_dropped_after_a_catch_up() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    send(&daemon, star("a", None)).await;
    send(&daemon, star("b", None)).await;
    send(&daemon, star("c", None)).await;
    send(&daemon, Request::Archive { session_id: "d".into() }).await;
    send(&daemon, Request::Archive { session_id: "e".into() }).await;
    let (mut sub, _) = subscribed(&daemon).await;

    remove_transcript(&daemon.claude_dir, "b");
    remove_transcript(&daemon.claude_dir, "e");
    // Any catch-up drops them; here the `conversations_index` one.
    let events = daemon.request_lines(&Request::ConversationsIndex).await;
    assert_eq!(events.last().unwrap()["event"], "done");
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["a", "c"], &["d"]));

    // And the search's.
    remove_transcript(&daemon.claude_dir, "a");
    let _: ConversationsSearchResponse =
        daemon.request(&Request::ConversationsSearch { query: String::new() }).await.unwrap();
    assert_eq!(next_marks_changed(&mut sub).await, marks(&["c"], &["d"]));
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn an_unreadable_or_unexpected_marks_file_reads_as_empty_and_is_overwritten() {
    for contents in ["not json", r#"{"starred":"a","archived":[]}"#] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("conversation-marks.json"), contents).unwrap();
        let daemon = daemon_with_conversations(dir.path()).await;
        let (_sub, snapshot) = subscribed(&daemon).await;
        assert_eq!(snapshot, Marks::default(), "{contents}");
        let _: AckResponse = daemon.request(&star("b", None)).await.unwrap();
        assert_eq!(read_marks_file(dir.path()), serde_json::json!({"starred": ["b"], "archived": []}));
        daemon.shutdown_and_join().await;
    }
}

#[tokio::test]
async fn the_lists_survive_a_daemon_restart_and_keep_the_first_of_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("conversation-marks.json"),
        r#"{"starred":["a","b","a"],"archived":["c","c"]}"#,
    )
    .unwrap();
    let daemon = daemon_with_conversations(dir.path()).await;
    assert_eq!(current(&daemon).await, marks(&["a", "b"], &["c"]));
    send(&daemon, star("d", Some(StarPosition::Edge(StarEdge::Top)))).await;
    daemon.shutdown_and_join().await;

    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    let (_sub, snapshot) = subscribed(&daemon).await;
    assert_eq!(snapshot, marks(&["d", "a", "b"], &["c"]));
    daemon.shutdown_and_join().await;
}
