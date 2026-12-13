//! The conversations requests over the socket (DESIGN.md §4.2, §4.6):
//! `conversations_search` / `conversations_show` answers, the
//! `conversations_index` stream, one build at a time with the waiting
//! request relaying the running build's progress, a panic in the
//! conversation processing returned as the request's error, and the
//! warming. Transcripts live in the harness's temp `claude_dir`.

mod support;

use shiibar_cc_proto::{
    ConversationsSearchResponse, ConversationsShowResponse, ListResponse, Request,
};
use shiibar_ccd::clock::SystemClock;
use shiibar_ccd::conversations::service::WARMING_INTERVAL;
use shiibar_ccd::conversations::{db, lock};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use support::TestDaemon;

fn user_line(uuid: &str, parent: Option<&str>, text: &str) -> String {
    let parent_json = match parent {
        Some(p) => format!("\"{p}\""),
        None => "null".to_string(),
    };
    format!(
        r#"{{"type":"user","uuid":"{uuid}","parentUuid":{parent_json},"isSidechain":false,"cwd":"/Users/example/project","message":{{"role":"user","content":{}}}}}"#,
        serde_json::to_string(text).unwrap()
    )
}

fn assistant_line(uuid: &str, parent: Option<&str>, text: &str) -> String {
    let parent_json = match parent {
        Some(p) => format!("\"{p}\""),
        None => "null".to_string(),
    };
    format!(
        r#"{{"type":"assistant","uuid":"{uuid}","parentUuid":{parent_json},"isSidechain":false,"cwd":"/Users/example/project","message":{{"role":"assistant","content":[{{"type":"text","text":{}}}]}}}}"#,
        serde_json::to_string(text).unwrap()
    )
}

fn write_transcript(claude_dir: &Path, session_id: &str, question: &str, answer: &str) {
    let dir = claude_dir.join("projects/-Users-example-project");
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [user_line("u1", None, question), assistant_line("a1", Some("u1"), answer)];
    std::fs::write(dir.join(format!("{session_id}.jsonl")), lines.join("\n")).unwrap();
}

fn search(query: &str) -> Request {
    Request::ConversationsSearch {
        query: query.to_string(),
    }
}

#[tokio::test]
async fn search_catches_up_and_answers_the_matching_conversations() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "find this marker", "ok");
    write_transcript(&daemon.claude_dir, "def-456", "something else", "ok");

    let resp: ConversationsSearchResponse = daemon.request(&search("marker")).await.unwrap();
    assert!(resp.ok);
    let ids: Vec<&str> = resp.conversations.iter().map(|c| c.session_id.as_str()).collect();
    assert_eq!(ids, vec!["abc-123"]);
    assert_eq!(resp.conversations[0].cwd.as_deref(), Some("/Users/example/project"));
    assert_eq!(resp.conversations[0].last_prompt.as_deref(), Some("find this marker"));
    assert_eq!(resp.conversations[0].excerpt.as_deref(), Some("find this marker"));

    // A blank query lists every conversation, without excerpts.
    let all: ConversationsSearchResponse = daemon.request(&search("  ")).await.unwrap();
    assert_eq!(all.conversations.len(), 2);
    assert!(all.conversations.iter().all(|c| c.excerpt.is_none()));
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_one_character_query_searches() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "find this marker", "ok");
    write_transcript(&daemon.claude_dir, "def-456", "something else", "ok");

    let resp: ConversationsSearchResponse = daemon.request(&search("f")).await.unwrap();
    assert!(resp.ok);
    let ids: Vec<&str> = resp.conversations.iter().map(|c| c.session_id.as_str()).collect();
    assert_eq!(ids, vec!["abc-123"]);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn show_answers_the_conversation_or_null() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "the question", "the answer");

    // Nothing indexed yet: show never catches up.
    let resp: ConversationsShowResponse = daemon
        .request(&Request::ConversationsShow {
            session_id: "abc-123".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(resp, ConversationsShowResponse { ok: true, conversation: None });

    let searched: ConversationsSearchResponse = daemon.request(&search("")).await.unwrap();
    let resp: ConversationsShowResponse = daemon
        .request(&Request::ConversationsShow {
            session_id: "abc-123".to_string(),
        })
        .await
        .unwrap();
    let conversation = resp.conversation.expect("indexed by the search");
    assert_eq!(conversation.updated_at, searched.conversations[0].updated_at);
    let texts: Vec<(&str, &str)> = conversation
        .messages
        .iter()
        .map(|m| (m.role.as_str(), m.text.as_str()))
        .collect();
    assert_eq!(texts, vec![("user", "the question"), ("assistant", "the answer")]);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn index_streams_start_progress_and_done_then_closes() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "hello", "world");

    let events = daemon.request_lines(&Request::ConversationsIndex).await;
    assert_eq!(events.first().unwrap()["event"], "start");
    assert_eq!(events.first().unwrap()["total"], 1);
    assert_eq!(events.first().unwrap()["full_build"], true);
    assert_eq!(
        events.last().unwrap(),
        &serde_json::json!({"event":"done","indexed":1,"removed":0})
    );

    write_transcript(&daemon.claude_dir, "def-456", "again", "ok");
    let events = daemon.request_lines(&Request::ConversationsIndex).await;
    assert_eq!(
        events.first().unwrap(),
        &serde_json::json!({"event":"start","total":1,"full_build":false})
    );
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_waiting_index_relays_the_running_build_and_a_search_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "hello marker", "ok");
    let db_path = dir.path().join("conversations-index.db");
    let _: Vec<serde_json::Value> = daemon.request_lines(&Request::ConversationsIndex).await;

    // Pose as a running build: hold the lock and record its progress.
    let held = lock::try_acquire(&lock::lock_path_for(&db_path)).unwrap().expect("lock free");
    let (mut db, _) = db::open_rw(&db_path).unwrap();
    db.reset_progress(7, true).unwrap();
    drop(db);

    let index = {
        let sock = daemon.sock_path.clone();
        tokio::spawn(async move { stream_lines(&sock, &Request::ConversationsIndex).await })
    };
    let searching = {
        let sock = daemon.sock_path.clone();
        tokio::spawn(async move { stream_lines(&sock, &search("marker")).await })
    };
    // The state requests are not held up by the waiting build requests.
    let list: ListResponse = tokio::time::timeout(Duration::from_secs(2), daemon.request(&Request::List))
        .await
        .expect("list must not wait for the index build")
        .unwrap();
    assert!(list.ok);
    // Long enough for at least one relay poll (250ms).
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(!searching.is_finished(), "a search waits for the running build");
    drop(held);

    let events = index.await.unwrap();
    assert!(
        events.contains(&serde_json::json!({"event":"start","total":7,"full_build":true})),
        "expected the relayed start, got {events:?}"
    );
    assert!(
        events.contains(&serde_json::json!({"event":"progress","done":0,"total":7})),
        "expected the relayed progress, got {events:?}"
    );
    assert_eq!(events.last().unwrap()["event"], "done");

    let found = searching.await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["conversations"][0]["session_id"], "abc-123");
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn a_panic_in_the_conversation_processing_is_the_request_error() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "hello", "world");
    // A pid file makes the catch-up ask the (panicking) liveness probe.
    std::fs::write(
        daemon.claude_dir.join("sessions/4242.json"),
        r#"{"pid":4242,"sessionId":"abc-123","cwd":"/Users/example/project"}"#,
    )
    .unwrap();
    daemon.probe.panics.store(true, Ordering::SeqCst);

    let resp: serde_json::Value = daemon.request(&search("hello")).await.unwrap();
    assert_eq!(resp["ok"], false);
    assert!(resp["error"].as_str().unwrap().contains("liveness probe failed in a test"));

    let events = daemon.request_lines(&Request::ConversationsIndex).await;
    let last = events.last().unwrap();
    assert_eq!(last["event"], "error");
    assert!(last["message"].as_str().unwrap().contains("liveness probe failed in a test"));

    // The daemon and the state handling keep going, and the lock was
    // released by the unwinding: the next catch-up succeeds.
    let list: ListResponse = daemon.request(&Request::List).await.unwrap();
    assert!(list.ok);
    daemon.probe.panics.store(false, Ordering::SeqCst);
    let resp: ConversationsSearchResponse = daemon.request(&search("hello")).await.unwrap();
    assert_eq!(resp.conversations.len(), 1);
    daemon.shutdown_and_join().await;
}

#[tokio::test]
async fn the_warming_catches_up_at_start_and_again_after_the_interval() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = TestDaemon::start(dir.path(), Arc::new(SystemClock)).await;
    write_transcript(&daemon.claude_dir, "abc-123", "hello", "world");
    let db_path = dir.path().join("conversations-index.db");

    daemon
        .conversations
        .start_warming(daemon.sleeper.clone(), Arc::new(tokio::sync::Notify::new()));
    // The first warming runs right away; the timer waits for the next one.
    daemon.sleeper.wait_pending(WARMING_INTERVAL).await;
    assert_eq!(indexed_ids(&db_path), vec!["abc-123"]);

    write_transcript(&daemon.claude_dir, "def-456", "again", "ok");
    assert_eq!(daemon.sleeper.fire(WARMING_INTERVAL), 1);
    // The next sleep is registered once the second warming has finished.
    daemon.sleeper.wait_pending(WARMING_INTERVAL).await;
    let mut ids = indexed_ids(&db_path);
    ids.sort();
    assert_eq!(ids, vec!["abc-123", "def-456"]);
    daemon.shutdown_and_join().await;
}

fn indexed_ids(db_path: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(db_path).unwrap();
    let mut stmt = conn.prepare("SELECT session_id FROM conversations").unwrap();
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Every response line of one request, until the daemon closes.
async fn stream_lines(sock: &Path, req: &Request) -> Vec<serde_json::Value> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = tokio::net::UnixStream::connect(sock).await.unwrap();
    let line = shiibar_cc_proto::codec::encode_line(req).unwrap();
    stream.write_all(line.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap() == 0 {
            return lines;
        }
        lines.push(serde_json::from_str(&line).unwrap());
    }
}
