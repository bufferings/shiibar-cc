//! Conversations module tests (DESIGN.md §4.4/§4.6): the library API with
//! fully injected dependencies (temp transcript/sessions dirs, temp DB
//! path, fake liveness probe). The requests that run it are tested in
//! `conversations_requests.rs`.
//!
//! Fixtures are small hand-written jsonl strings true to the real
//! transcript structure (uuid / parentUuid / isSidechain / block-array
//! content), written into temp dirs at runtime — no machine paths, no real
//! user data, and the flock is always on the injected DB path, never the
//! real state dir.

use shiibar_ccd::conversations::{
    Deps, ProgressEvent, db, live::LivenessProbe, lock, run_index, run_search,
    run_show,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

// ---------- fixtures ----------

struct FakeProbe {
    live: Vec<i32>,
}

impl LivenessProbe for FakeProbe {
    fn is_live_claude(&self, pid: i32) -> bool {
        self.live.contains(&pid)
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    projects: PathBuf,
    sessions: PathBuf,
    db_path: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let sessions = dir.path().join("sessions");
        let db_path = dir.path().join("state/conversations-index.db");
        fs::create_dir_all(&projects).unwrap();
        fs::create_dir_all(&sessions).unwrap();
        Fixture {
            _dir: dir,
            projects,
            sessions,
            db_path,
        }
    }

    fn deps(&self) -> Deps {
        self.deps_with_probe(FakeProbe { live: vec![] })
    }

    fn deps_with_probe(&self, probe: FakeProbe) -> Deps {
        Deps {
            projects_dir: self.projects.clone(),
            sessions_dir: self.sessions.clone(),
            db_path: self.db_path.clone(),
            probe: Box::new(probe),
            home_dir: Some("/Users/example".to_string()),
        }
    }

    /// Write `<projects>/<slug>/<session_id>.jsonl` and pin its mtime so
    /// ordering and diff tests are deterministic.
    fn write_transcript(&self, slug: &str, session_id: &str, lines: &[String], mtime_secs: u64) {
        let dir = self.projects.join(slug);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{session_id}.jsonl"));
        fs::write(&path, lines.join("\n")).unwrap();
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(mtime_secs);
        let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(mtime).unwrap();
    }

    fn write_pid_file(&self, pid: i32, session_id: &str) {
        fs::write(
            self.sessions.join(format!("{pid}.json")),
            format!(r#"{{"pid":{pid},"sessionId":"{session_id}","cwd":"/Users/example/p"}}"#),
        )
        .unwrap();
    }
}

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

fn simple_conversation(question: &str, answer: &str) -> Vec<String> {
    vec![
        user_line("u1", None, question),
        assistant_line("a1", Some("u1"), answer),
    ]
}

fn search_ids(deps: &Deps, query: Option<&str>) -> Vec<String> {
    run_search(deps, query, &mut || {})
        .unwrap()
        .into_iter()
        .map(|r| r.session_id)
        .collect()
}

// ---------- indexing and browse ----------

#[test]
fn browse_lists_all_conversations_newest_first() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug-a",
        "older",
        &simple_conversation("first topic", "ok"),
        1_000,
    );
    fx.write_transcript(
        "slug-a",
        "newest",
        &simple_conversation("third topic", "ok"),
        3_000,
    );
    fx.write_transcript(
        "slug-b",
        "middle",
        &simple_conversation("second topic", "ok"),
        2_000,
    );
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, None), vec!["newest", "middle", "older"]);
}

#[test]
fn index_emits_start_progress_shape_and_is_idempotent() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "world"), 1_000);
    let deps = fx.deps();
    let mut events = Vec::new();
    run_index(&deps, &mut |e| events.push(e)).unwrap();
    assert_eq!(
        events.first(),
        Some(&ProgressEvent::Start {
            total: 1,
            full_build: true
        })
    );
    assert_eq!(
        events.last(),
        Some(&ProgressEvent::Done {
            indexed: 1,
            removed: 0
        })
    );
    // Second run: nothing changed, still succeeds, indexes nothing.
    let mut events = Vec::new();
    run_index(&deps, &mut |e| events.push(e)).unwrap();
    assert_eq!(
        events.last(),
        Some(&ProgressEvent::Done {
            indexed: 0,
            removed: 0
        })
    );
}

#[test]
fn subagent_transcripts_below_the_session_level_are_not_conversations() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "real",
        &simple_conversation("real one", "ok"),
        1_000,
    );
    // <slug>/<session>/subagents/agent-x.jsonl — deeper than the §4.6
    // source pattern; must not appear as a conversation.
    let deep = fx.projects.join("slug/real/subagents");
    fs::create_dir_all(&deep).unwrap();
    fs::write(
        deep.join("agent-x.jsonl"),
        simple_conversation("subagent chatter", "ok").join("\n"),
    )
    .unwrap();
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, None), vec!["real"]);
}

// ---------- diff updates ----------

#[test]
fn changed_added_and_removed_files_are_reflected() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("original topic", "ok"),
        1_000,
    );
    fx.write_transcript("slug", "gone", &simple_conversation("doomed", "ok"), 1_500);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("original")), vec!["s1"]);
    assert_eq!(search_ids(&deps, Some("doomed")), vec!["gone"]);

    // Change s1 (content + mtime), add s2, remove "gone".
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("replacement topic", "ok"),
        2_000,
    );
    fx.write_transcript("slug", "s2", &simple_conversation("brand new", "ok"), 3_000);
    fs::remove_file(fx.projects.join("slug/gone.jsonl")).unwrap();

    assert_eq!(search_ids(&deps, Some("replacement")), vec!["s1"]);
    assert!(search_ids(&deps, Some("original")).is_empty());
    assert_eq!(search_ids(&deps, Some("brand")), vec!["s2"]);
    assert!(search_ids(&deps, Some("doomed")).is_empty());
    assert_eq!(search_ids(&deps, None), vec!["s2", "s1"]);
}

#[test]
fn unchanged_stat_means_no_reread() {
    // Same (path, mtime, size): the file is NOT re-read (§4.6 stat sweep).
    let fx = Fixture::new();
    let original = simple_conversation("stable topic", "ok");
    fx.write_transcript("slug", "s1", &original, 1_000);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("stable")), vec!["s1"]);

    // Rewrite with SAME byte length and pin the SAME mtime: index must
    // keep the old extraction (proof that unchanged stats skip the file).
    let swapped = simple_conversation("stible topic", "ok"); // same length
    fx.write_transcript("slug", "s1", &swapped, 1_000);
    assert_eq!(search_ids(&deps, Some("stable")), vec!["s1"]);
    assert!(search_ids(&deps, Some("stible")).is_empty());
}

// ---------- files without a human utterance (§4.6 "index contents") ----------

/// A transcript that only ran a slash command: the command record and its
/// output are excluded from the utterance sequence (§4.6).
fn slash_command_only() -> Vec<String> {
    vec![
        r#"{"type":"user","uuid":"cn","parentUuid":null,"isSidechain":false,"cwd":"/Users/example/project","message":{"role":"user","content":"<command-name>/model</command-name>"}}"#.to_string(),
        r#"{"type":"user","uuid":"cs","parentUuid":"cn","isSidechain":false,"cwd":"/Users/example/project","message":{"role":"user","content":"<local-command-stdout>Set model</local-command-stdout>"}}"#.to_string(),
    ]
}

fn title_only() -> Vec<String> {
    vec![r#"{"type":"custom-title","customTitle":"Named only","sessionId":"x"}"#.to_string()]
}

fn assistant_only() -> Vec<String> {
    vec![assistant_line("a1", None, "a reply with no prompt")]
}

/// No utterance line at all: only bookkeeping records.
fn no_utterance_lines() -> Vec<String> {
    vec![r#"{"type":"file-history-snapshot","messageId":"m1"}"#.to_string()]
}

fn unregistered_ids(db_path: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(db_path).unwrap();
    let mut stmt = conn
        .prepare("SELECT session_id FROM unregistered_files ORDER BY session_id")
        .unwrap();
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

fn done_event(deps: &Deps) -> ProgressEvent {
    let mut events = Vec::new();
    run_index(deps, &mut |e| events.push(e)).unwrap();
    *events.last().unwrap()
}

#[test]
fn transcripts_without_a_human_utterance_are_not_conversations() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "slash", &slash_command_only(), 1_000);
    fx.write_transcript("slug", "titled", &title_only(), 1_100);
    fx.write_transcript("slug", "reply", &assistant_only(), 1_200);
    fx.write_transcript("slug", "bare", &no_utterance_lines(), 1_300);
    fx.write_transcript(
        "slug",
        "real",
        &simple_conversation("project question", "ok"),
        900,
    );
    let deps = fx.deps();

    // Browse and query alike leave them out; the real conversation's
    // result is the same as without them.
    assert_eq!(search_ids(&deps, None), vec!["real"]);
    assert!(search_ids(&deps, Some("Named")).is_empty());
    assert!(search_ids(&deps, Some("reply")).is_empty());
    // The folder label (`project`, home-relative) of every file is the
    // same; only the conversation matches.
    assert_eq!(search_ids(&deps, Some("roject")), vec!["real"]);
    let rows = run_search(&deps, Some("project"), &mut || {}).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id, "real");
    assert_eq!(rows[0].last_prompt.as_deref(), Some("project question"));

    // show answers as for an id that is not in the index (exit 2).
    for id in ["slash", "titled", "reply", "bare"] {
        assert!(run_show(&deps, id).unwrap().is_none(), "{id}");
    }
    assert!(run_show(&deps, "real").unwrap().is_some());
}

#[test]
fn a_file_that_gains_a_human_utterance_is_registered_on_the_next_catch_up() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &slash_command_only(), 1_000);
    let deps = fx.deps();
    assert!(search_ids(&deps, None).is_empty());

    let mut lines = slash_command_only();
    lines.push(user_line("u1", Some("cs"), "now a real prompt"));
    fx.write_transcript("slug", "s1", &lines, 2_000);
    assert_eq!(search_ids(&deps, None), vec!["s1"]);
    assert_eq!(search_ids(&deps, Some("real prompt")), vec!["s1"]);
    let shown = run_show(&deps, "s1").unwrap().expect("registered");
    assert_eq!(shown.messages[0].text, "now a real prompt");
    assert!(unregistered_ids(&fx.db_path).is_empty());
}

#[test]
fn a_conversation_that_loses_its_human_utterances_is_removed_and_counted() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("soon gone", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    assert_eq!(search_ids(&deps, None), vec!["s1"]);

    // A rewind or rewrite can leave the file without a human utterance.
    fx.write_transcript("slug", "s1", &assistant_only(), 2_000);
    assert_eq!(
        done_event(&deps),
        ProgressEvent::Done {
            indexed: 1,
            removed: 1
        }
    );
    assert!(search_ids(&deps, None).is_empty());
    assert!(search_ids(&deps, Some("soon")).is_empty());
    assert!(run_show(&deps, "s1").unwrap().is_none());
}

#[test]
fn an_unchanged_unregistered_file_is_not_re_read() {
    let fx = Fixture::new();
    let original = vec![user_line("u1", None, "<command-name>/stat</command-name>")];
    fx.write_transcript("slug", "s1", &original, 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    assert_eq!(unregistered_ids(&fx.db_path), vec!["s1"]);

    // Nothing changed: the catch-up re-reads nothing.
    let mut events = Vec::new();
    run_index(&deps, &mut |e| events.push(e)).unwrap();
    assert_eq!(
        events.first(),
        Some(&ProgressEvent::Start {
            total: 0,
            full_build: false
        })
    );
    assert_eq!(
        events.last(),
        Some(&ProgressEvent::Done {
            indexed: 0,
            removed: 0
        })
    );

    // Same byte length, same pinned mtime, now with a human utterance:
    // the file is still not re-read (proof that the recorded stat skips it).
    let swapped = vec![user_line("u1", None, "a plain prompt that is thirty four")];
    assert_eq!(swapped[0].len(), original[0].len());
    fx.write_transcript("slug", "s1", &swapped, 1_000);
    assert!(search_ids(&deps, None).is_empty());
}

#[test]
fn a_deleted_unregistered_file_loses_its_record_without_counting_as_removed() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &title_only(), 1_000);
    fx.write_transcript("slug", "real", &simple_conversation("kept", "ok"), 900);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    assert_eq!(unregistered_ids(&fx.db_path), vec!["s1"]);

    fs::remove_file(fx.projects.join("slug/s1.jsonl")).unwrap();
    assert_eq!(
        done_event(&deps),
        ProgressEvent::Done {
            indexed: 0,
            removed: 0
        }
    );
    assert!(unregistered_ids(&fx.db_path).is_empty());
    assert_eq!(search_ids(&deps, None), vec!["real"]);
}

// ---------- sessions started non-interactively (§4.6 "index contents", §8.67) ----------

/// An utterance line carrying `entrypoint` (§7-13).
fn line_from(kind: &str, uuid: &str, parent: Option<&str>, text: &str, entrypoint: &str) -> String {
    let line = match kind {
        "user" => user_line(uuid, parent, text),
        _ => assistant_line(uuid, parent, text),
    };
    let mut value: serde_json::Value = serde_json::from_str(&line).unwrap();
    value["entrypoint"] = serde_json::Value::String(entrypoint.to_string());
    value.to_string()
}

/// A `claude -p` transcript: a leading bookkeeping line without
/// `entrypoint`, then utterance lines that all carry `sdk-cli`.
fn sdk_cli_conversation(question: &str) -> Vec<String> {
    vec![
        r#"{"type":"queue-operation","operation":"enqueue","sessionId":"x"}"#.to_string(),
        line_from("user", "u1", None, question, "sdk-cli"),
        line_from("assistant", "a1", Some("u1"), "scripted answer", "sdk-cli"),
    ]
}

#[test]
fn transcripts_whose_every_entrypoint_is_sdk_cli_are_not_conversations() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "scripted", &sdk_cli_conversation("scripted request"), 2_000);
    fx.write_transcript("slug", "plain", &simple_conversation("plain request", "ok"), 1_000);
    fx.write_transcript(
        "slug",
        "cli",
        &[
            line_from("user", "u1", None, "typed request", "cli"),
            line_from("assistant", "a1", Some("u1"), "ok", "cli"),
        ],
        1_100,
    );
    fx.write_transcript(
        "slug",
        "resumed",
        &[
            line_from("user", "u1", None, "scripted start", "sdk-cli"),
            line_from("assistant", "a1", Some("u1"), "ok", "sdk-cli"),
            line_from("user", "u2", Some("a1"), "resumed by hand", "cli"),
        ],
        1_200,
    );
    let deps = fx.deps();

    assert_eq!(search_ids(&deps, None), vec!["resumed", "cli", "plain"]);
    assert!(search_ids(&deps, Some("scripted request")).is_empty());
    assert!(search_ids(&deps, Some("scripted answer")).is_empty());
    assert_eq!(search_ids(&deps, Some("request")), vec!["cli", "plain"]);
    // show answers as for an id that is not in the index (exit 2).
    assert!(run_show(&deps, "scripted").unwrap().is_none());
    for id in ["plain", "cli", "resumed"] {
        assert!(run_show(&deps, id).unwrap().is_some(), "{id}");
    }
    assert_eq!(unregistered_ids(&fx.db_path), vec!["scripted"]);
}

#[test]
fn an_unchanged_sdk_cli_file_is_not_re_read() {
    let fx = Fixture::new();
    let original = vec![line_from("user", "u1", None, "scripted run", "sdk-cli")];
    fx.write_transcript("slug", "s1", &original, 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    assert_eq!(unregistered_ids(&fx.db_path), vec!["s1"]);

    let mut events = Vec::new();
    run_index(&deps, &mut |e| events.push(e)).unwrap();
    assert_eq!(
        events.first(),
        Some(&ProgressEvent::Start {
            total: 0,
            full_build: false
        })
    );

    // Same byte length, same pinned mtime, now an interactive line: the
    // file is still not re-read (proof that the recorded stat skips it).
    let swapped = vec![line_from("user", "u1", None, "typed by hand...", "cli")];
    assert_eq!(swapped[0].len(), original[0].len());
    fx.write_transcript("slug", "s1", &swapped, 1_000);
    assert!(search_ids(&deps, None).is_empty());
}

#[test]
fn an_sdk_cli_file_that_gains_a_cli_line_is_registered_on_the_next_catch_up() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &sdk_cli_conversation("scripted start"), 1_000);
    let deps = fx.deps();
    assert!(search_ids(&deps, None).is_empty());

    let mut lines = sdk_cli_conversation("scripted start");
    lines.push(line_from("user", "u2", Some("a1"), "continued by hand", "cli"));
    fx.write_transcript("slug", "s1", &lines, 2_000);
    assert_eq!(search_ids(&deps, None), vec!["s1"]);
    assert_eq!(search_ids(&deps, Some("continued")), vec!["s1"]);
    let shown = run_show(&deps, "s1").unwrap().expect("registered");
    assert_eq!(shown.messages.last().unwrap().text, "continued by hand");
    assert!(unregistered_ids(&fx.db_path).is_empty());
}

#[test]
fn a_registered_conversation_rewritten_to_only_sdk_cli_is_removed_and_counted() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("soon scripted", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    assert_eq!(search_ids(&deps, None), vec!["s1"]);

    fx.write_transcript("slug", "s1", &sdk_cli_conversation("soon scripted"), 2_000);
    assert_eq!(
        done_event(&deps),
        ProgressEvent::Done {
            indexed: 1,
            removed: 1
        }
    );
    assert!(search_ids(&deps, None).is_empty());
    assert!(run_show(&deps, "s1").unwrap().is_none());
    assert_eq!(unregistered_ids(&fx.db_path), vec!["s1"]);
}

#[test]
fn a_previous_schema_index_holding_an_sdk_cli_conversation_drops_it_on_the_full_rebuild() {
    // An index written by the previous schema (version 4) registered a
    // `claude -p` transcript as a conversation. The version mismatch
    // rebuilds it in full, and the rebuild leaves the file out (§4.6).
    let fx = Fixture::new();
    fx.write_transcript("slug", "scripted", &sdk_cli_conversation("scripted request"), 2_000);
    fx.write_transcript("slug", "real", &simple_conversation("kept", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute_batch(
        "DELETE FROM unregistered_files;
         INSERT INTO conversations(session_id, path, mtime_ns, size, cwd, title, live, updated_at, last_prompt)
             VALUES('scripted', '/Users/example/scripted.jsonl', 0, 0, '/Users/example/project', 'scripted request', 0, 2000, 'scripted request');
         INSERT INTO messages(text, session_id, seq, role) VALUES('scripted request', 'scripted', '0', 'user');
         UPDATE meta SET value='4' WHERE key='schema_version';",
    )
    .unwrap();
    drop(conn);
    assert!(run_show(&deps, "scripted").unwrap().is_some());

    let mut full_build_seen = false;
    let ids: Vec<String> = run_search(&deps, None, &mut || full_build_seen = true)
        .unwrap()
        .into_iter()
        .map(|r| r.session_id)
        .collect();
    assert!(
        full_build_seen,
        "an older schema version must be a full build"
    );
    assert_eq!(ids, vec!["real"]);
    assert!(search_ids(&deps, Some("scripted")).is_empty());
    assert!(run_show(&deps, "scripted").unwrap().is_none());
    assert_eq!(unregistered_ids(&fx.db_path), vec!["scripted"]);
}

// ---------- live/past ----------

#[test]
fn live_flag_follows_the_pid_registry_and_probe() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "session-live",
        &simple_conversation("hi", "ok"),
        1_000,
    );
    fx.write_pid_file(4242, "session-live");

    let deps = fx.deps_with_probe(FakeProbe { live: vec![4242] });
    let rows = run_search(&deps, None, &mut || {}).unwrap();
    assert!(rows[0].live);

    // Process died: next catch-up flips the flag back.
    let deps = fx.deps_with_probe(FakeProbe { live: vec![] });
    let rows = run_search(&deps, None, &mut || {}).unwrap();
    assert!(!rows[0].live);
}

// ---------- search semantics ----------

#[test]
fn multi_term_query_is_an_and_across_mixed_term_lengths() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "both",
        &simple_conversation("the zq marker and the sqlite word", "ok"),
        3_000,
    );
    fx.write_transcript(
        "slug",
        "only-short",
        &simple_conversation("the zq marker alone", "ok"),
        2_000,
    );
    fx.write_transcript(
        "slug",
        "only-long",
        &simple_conversation("the sqlite word alone", "ok"),
        1_000,
    );
    let deps = fx.deps();
    // "zq" (2 chars -> LIKE) AND "sqlite" (3+ -> MATCH): intersection.
    assert_eq!(search_ids(&deps, Some("zq sqlite")), vec!["both"]);
    assert_eq!(search_ids(&deps, Some("zq")), vec!["both", "only-short"]);
    assert_eq!(search_ids(&deps, Some("sqlite")), vec!["both", "only-long"]);
    assert!(search_ids(&deps, Some("zq sqlite missing")).is_empty());
}

#[test]
fn terms_match_across_title_cwd_and_body_combined() {
    // AND semantics are over the COMBINED title+cwd+body (§4.6): here one
    // term hits the title, the other the body.
    let fx = Fixture::new();
    let mut lines = simple_conversation("some plain question", "a body keyword answer");
    lines.push(
        r#"{"type":"ai-title","aiTitle":"Refactor the widget pipeline","sessionId":"s1"}"#
            .to_string(),
    );
    fx.write_transcript("slug", "s1", &lines, 1_000);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("widget keyword")), vec!["s1"]);
    // The folder label matches too (fixture cwd is /Users/example/project
    // with the home /Users/example: the label is `project`).
    assert_eq!(search_ids(&deps, Some("widget project")), vec!["s1"]);
}

// ---------- the folder is matched by its display label ----------

/// A one-exchange conversation whose lines carry `cwd`.
fn conversation_in(cwd: &str, question: &str) -> Vec<String> {
    let line = |kind: &str, uuid: &str, parent: &str, content: String| {
        format!(
            r#"{{"type":"{kind}","uuid":"{uuid}","parentUuid":{parent},"isSidechain":false,"cwd":{},"message":{{"role":"{kind}","content":{content}}}}}"#,
            serde_json::to_string(cwd).unwrap()
        )
    };
    vec![
        line("user", "u1", "null", serde_json::to_string(question).unwrap()),
        line("assistant", "a1", "\"u1\"", r#"[{"type":"text","text":"ok"}]"#.to_string()),
    ]
}

#[test]
fn a_term_only_in_a_hidden_upper_folder_does_not_match() {
    // §4.6 "search": the folder matches by its display label (§4.5): the
    // last two components of the home-relative path.
    let fx = Fixture::new();
    fx.write_transcript("slug", "deep", &conversation_in("/Users/example/work/clients/acme/app", "hello"), 1_000);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("acme/app")), vec!["deep"]);
    assert_eq!(search_ids(&deps, Some("app")), vec!["deep"]);
    assert!(search_ids(&deps, Some("clients")).is_empty(), "a hidden upper folder");
    assert!(search_ids(&deps, Some("work")).is_empty(), "a hidden upper folder");
    assert!(search_ids(&deps, Some("example")).is_empty(), "the home directory itself");
}

#[test]
fn a_conversation_in_the_home_directory_matches_by_the_tilde_label() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "home", &conversation_in("/Users/example", "hello"), 1_000);
    fx.write_transcript("slug", "other", &conversation_in("/Users/example/demo", "hello"), 900);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("~")), vec!["home"]);
    assert!(search_ids(&deps, Some("Users")).is_empty());
}

#[test]
fn a_folder_outside_the_home_directory_matches_by_its_last_two_components() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "opt", &conversation_in("/opt/build/shiibar/worktree", "hello"), 1_000);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("shiibar/worktree")), vec!["opt"]);
    assert!(search_ids(&deps, Some("build")).is_empty());
}

#[test]
fn an_index_of_the_previous_schema_is_rebuilt_with_the_folder_label() {
    // An index written while the synthetic row held the whole cwd
    // (schema version 5): the version mismatch rebuilds it, and a term in
    // the hidden upper folder stops matching.
    let fx = Fixture::new();
    fx.write_transcript("slug", "deep", &conversation_in("/Users/example/work/clients/acme/app", "hello"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute_batch(
        "UPDATE messages SET text = 'Title\n/Users/example/work/clients/acme/app' WHERE role = 'meta';
         UPDATE meta SET value='5' WHERE key='schema_version';",
    )
    .unwrap();
    drop(conn);

    let mut full_build_seen = false;
    let rows = run_search(&deps, Some("clients"), &mut || full_build_seen = true).unwrap();
    assert!(full_build_seen, "an older schema version must be a full build");
    assert!(rows.is_empty(), "the rebuilt row holds the label only");
    assert_eq!(search_ids(&deps, Some("acme")), vec!["deep"]);
}

// ---------- excerpts ----------

fn excerpts(deps: &Deps, query: Option<&str>) -> Vec<(String, Option<String>)> {
    run_search(deps, query, &mut || {})
        .unwrap()
        .into_iter()
        .map(|r| (r.session_id, r.excerpt))
        .collect()
}

#[test]
fn the_excerpt_is_the_latest_occurrence_across_human_and_claude_messages() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &[
            user_line("u1", None, "first needle question"),
            assistant_line("a1", Some("u1"), "an answer with the needle again"),
            user_line("u2", Some("a1"), "a follow-up without it"),
        ],
        1_000,
    );
    let deps = fx.deps();
    assert_eq!(
        excerpts(&deps, Some("needle")),
        vec![("s1".to_string(), Some("an answer with the needle again".to_string()))]
    );
}

#[test]
fn the_excerpt_takes_the_latest_occurrence_of_any_term() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &[
            user_line("u1", None, "about rust"),
            assistant_line("a1", Some("u1"), "sqlite is in this one"),
            user_line("u2", Some("a1"), "and rust once more"),
        ],
        1_000,
    );
    let deps = fx.deps();
    // `rust` (FTS) is latest; `sq` (LIKE) is older.
    assert_eq!(excerpts(&deps, Some("sq rust"))[0].1.as_deref(), Some("and rust once more"));
    // A LIKE term alone.
    assert_eq!(excerpts(&deps, Some("sq"))[0].1.as_deref(), Some("sqlite is in this one"));
}

#[test]
fn the_excerpt_strips_claudes_markdown_and_cuts_the_lead() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &[
            user_line("u1", None, "question"),
            assistant_line(
                "a1",
                Some("u1"),
                "## Result\n\nThe first line of a long answer goes here, and then **the needle** shows\nwith `more` text",
            ),
        ],
        1_000,
    );
    let deps = fx.deps();
    assert_eq!(
        excerpts(&deps, Some("needle"))[0].1.as_deref(),
        Some("\u{2026}here, and then the needle shows with more text")
    );
}

#[test]
fn a_match_only_in_the_title_or_folder_has_no_excerpt() {
    let fx = Fixture::new();
    let mut lines = conversation_in("/Users/example/demo/widgets", "hello there");
    lines.push(r#"{"type":"ai-title","aiTitle":"Gadget refactor","sessionId":"s1"}"#.to_string());
    fx.write_transcript("slug", "s1", &lines, 1_000);
    let deps = fx.deps();
    assert_eq!(excerpts(&deps, Some("gadget")), vec![("s1".to_string(), None)]);
    assert_eq!(excerpts(&deps, Some("widgets")), vec![("s1".to_string(), None)]);
    // One term in the title, one in a message: the message gives the
    // excerpt.
    assert_eq!(excerpts(&deps, Some("gadget hello"))[0].1.as_deref(), Some("hello there"));
}

#[test]
fn browse_has_no_excerpt() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("needle", "ok"), 1_000);
    let deps = fx.deps();
    assert_eq!(excerpts(&deps, None), vec![("s1".to_string(), None)]);
    assert_eq!(excerpts(&deps, Some("  ")), vec![("s1".to_string(), None)]);
}

#[test]
fn two_char_like_terms_escape_wildcards() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "literal",
        &simple_conversation("progress: 5% done", "ok"),
        2_000,
    );
    fx.write_transcript(
        "slug",
        "other",
        &simple_conversation("progress: 5x done", "ok"),
        1_000,
    );
    let deps = fx.deps();
    // "5%" must match the literal percent sign only, not "5<anything>".
    assert_eq!(search_ids(&deps, Some("5%")), vec!["literal"]);
    // "_d" must match the literal underscore only.
    fx.write_transcript(
        "slug",
        "underscore",
        &simple_conversation("a_d marker", "ok"),
        3_000,
    );
    fx.write_transcript(
        "slug",
        "plain",
        &simple_conversation("aXd marker", "ok"),
        500,
    );
    assert_eq!(search_ids(&deps, Some("_d")), vec!["underscore"]);
}

#[test]
fn match_terms_are_quoted_against_fts5_query_syntax() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation(r#"he said "hello" and left"#, "the abc* pattern"),
        1_000,
    );
    let deps = fx.deps();
    // Embedded double quote must not break the query.
    assert_eq!(
        search_ids(&deps, Some(r#"said"hello"#)),
        Vec::<String>::new()
    );
    assert_eq!(search_ids(&deps, Some(r#""hello""#)), vec!["s1"]);
    // "abc*" is a literal, not a prefix query: "abcX" must not match.
    fx.write_transcript(
        "slug",
        "s2",
        &simple_conversation("the abcX pattern", "ok"),
        2_000,
    );
    assert_eq!(search_ids(&deps, Some("abc*")), vec!["s1"]);
    // Operator words are literals inside the phrase.
    assert!(search_ids(&deps, Some("NEAR(")).is_empty());
}

#[test]
fn search_is_case_insensitive_on_both_paths() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("Rust and SQLite together", "ok"),
        1_000,
    );
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("rust")), vec!["s1"]); // MATCH path
    assert_eq!(search_ids(&deps, Some("sqlite")), vec!["s1"]);
    assert_eq!(search_ids(&deps, Some("RU")), vec!["s1"]); // LIKE path (ASCII fold)
}

#[test]
fn multibyte_terms_search_by_character_count() {
    // Two CJK characters = one valid 2-char term (LIKE path); three = the
    // MATCH path. Text uses escapes to keep this file ASCII-only.
    let fx = Fixture::new();
    let text = "prefix \u{691c}\u{7d22}\u{6a5f}\u{80fd} suffix"; // "search feature" in Japanese
    fx.write_transcript("slug", "jp", &simple_conversation(text, "ok"), 1_000);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("\u{691c}\u{7d22}")), vec!["jp"]);
    assert_eq!(
        search_ids(&deps, Some("\u{691c}\u{7d22}\u{6a5f}")),
        vec!["jp"]
    );
    assert!(search_ids(&deps, Some("\u{6a5f}\u{691c}")).is_empty());
}

#[test]
fn query_trim_split_and_blank_rules() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("alpha beta", "ok"),
        1_000,
    );
    fx.write_transcript("slug", "s2", &simple_conversation("gamma", "ok"), 2_000);
    let deps = fx.deps();
    // Surrounding ASCII + ideographic whitespace is trimmed; terms split.
    assert_eq!(
        search_ids(&deps, Some(" \u{3000}alpha\u{3000}beta ")),
        vec!["s1"]
    );
    // Blank query = browse (every conversation, newest first).
    assert_eq!(search_ids(&deps, Some(" \u{3000} ")), vec!["s2", "s1"]);
    assert_eq!(search_ids(&deps, Some("")), vec!["s2", "s1"]);
}

#[test]
fn one_character_terms_search_through_like() {
    // The letters searched below occur neither in "ok" nor in the indexed
    // cwd ("/Users/example/project").
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("fizz bin", "ok"), 1_000);
    fx.write_transcript("slug", "s2", &simple_conversation("why", "ok"), 2_000);
    // "%" / "_" are literals, not LIKE wildcards.
    fx.write_transcript("slug", "s3", &simple_conversation("100% done_", "ok"), 3_000);
    let deps = fx.deps();
    // Case-insensitive on the LIKE path.
    assert_eq!(search_ids(&deps, Some("h")), vec!["s2"]);
    assert_eq!(search_ids(&deps, Some("H")), vec!["s2"]);
    assert_eq!(search_ids(&deps, Some("b")), vec!["s1"]);
    assert!(search_ids(&deps, Some("q")).is_empty());
    assert_eq!(search_ids(&deps, Some("%")), vec!["s3"]);
    assert_eq!(search_ids(&deps, Some("_")), vec!["s3"]);
    // Terms of mixed lengths (1 and 2 = LIKE, 3+ = MATCH) are AND-ed.
    assert_eq!(search_ids(&deps, Some("f zz bin")), vec!["s1"]);
    assert_eq!(search_ids(&deps, Some("w hy")), vec!["s2"]);
    assert!(search_ids(&deps, Some("h bin")).is_empty());
    // One multi-byte character is a 1-character term.
    fx.write_transcript(
        "slug",
        "jp",
        &simple_conversation("prefix \u{691c}\u{7d22} suffix", "ok"),
        4_000,
    );
    assert_eq!(search_ids(&deps, Some("\u{7d22}")), vec!["jp"]);
}

#[test]
fn zero_matches_is_a_success_with_an_empty_list() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("something", "ok"), 1_000);
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("nomatchword")), Vec::<String>::new());
}

// ---------- show ----------

#[test]
fn show_returns_the_full_utterance_sequence_without_the_meta_row() {
    let fx = Fixture::new();
    let mut lines = vec![
        user_line("u1", None, "first question"),
        assistant_line("a1", Some("u1"), "first answer"),
        user_line("u2", Some("a1"), "second question"),
        assistant_line("a2", Some("u2"), "second answer"),
    ];
    lines
        .push(r#"{"type":"ai-title","aiTitle":"A searchable title","sessionId":"s1"}"#.to_string());
    fx.write_transcript("slug", "s1", &lines, 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    let shown = run_show(&deps, "s1")
        .unwrap()
        .expect("indexed conversation");
    assert_eq!(shown.title.as_deref(), Some("A searchable title"));
    assert_eq!(shown.cwd.as_deref(), Some("/Users/example/project"));
    let seq: Vec<(i64, &str, &str)> = shown
        .messages
        .iter()
        .map(|m| (m.seq, m.role.as_str(), m.text.as_str()))
        .collect();
    assert_eq!(
        seq,
        vec![
            (0, "user", "first question"),
            (1, "assistant", "first answer"),
            (2, "user", "second question"),
            (3, "assistant", "second answer"),
        ]
    );
}

#[test]
fn show_updated_at_equals_the_search_value_for_the_same_conversation() {
    // §4.4: show's updated_at is the value search returns for the same
    // conversation, so the pane can age the end marker from show alone.
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("older one", "ok"), 1_000);
    fx.write_transcript("slug", "s2", &simple_conversation("newer one", "ok"), 2_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    let rows = run_search(&deps, None, &mut || {}).unwrap();
    assert_eq!(rows.len(), 2);
    for row in &rows {
        let shown = run_show(&deps, &row.session_id).unwrap().expect("indexed");
        assert_eq!(shown.updated_at, row.updated_at, "{}", row.session_id);
    }
    // The two conversations differ, so equality is not a shared constant.
    assert_ne!(rows[0].updated_at, rows[1].updated_at);
}

#[test]
fn show_does_not_catch_up() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("before edit", "ok"),
        1_000,
    );
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    // Change the transcript afterwards: show still answers from the DB.
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("after edit", "ok"),
        2_000,
    );
    let shown = run_show(&deps, "s1").unwrap().unwrap();
    assert_eq!(shown.messages[0].text, "before edit");
}

#[test]
fn show_unknown_session_is_not_found() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    assert!(run_show(&deps, "no-such-id").unwrap().is_none());
}

#[test]
fn show_with_no_database_yet_is_not_found() {
    let fx = Fixture::new();
    let deps = fx.deps();
    assert!(run_show(&deps, "anything").unwrap().is_none());
}

// ---------- rebuilds ----------

#[test]
fn schema_version_mismatch_triggers_a_full_rebuild() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("survives rebuild", "ok"),
        1_000,
    );
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    // Sabotage the schema version.
    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute(
        "UPDATE meta SET value='999999' WHERE key='schema_version'",
        [],
    )
    .unwrap();
    drop(conn);

    let mut full_build_seen = false;
    let rows = run_search(&deps, Some("survives"), &mut || full_build_seen = true).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(full_build_seen, "version mismatch must be a full build");
    assert_eq!(rows[0].last_prompt.as_deref(), Some("survives rebuild"));
}

#[test]
fn a_previous_schema_without_last_prompt_is_rebuilt_and_gains_it() {
    // Simulate an index written by the previous schema (version 2, no
    // `last_prompt` column): the next search must detect the version
    // mismatch, rebuild in full, and answer with `last_prompt` filled in.
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &[
            user_line("u1", None, "older prompt"),
            assistant_line("a1", Some("u1"), "answer"),
            user_line("u2", Some("a1"), "newest prompt\nwith a second line"),
        ],
        1_000,
    );
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute_batch(
        "ALTER TABLE conversations DROP COLUMN last_prompt;
         UPDATE meta SET value='2' WHERE key='schema_version';",
    )
    .unwrap();
    drop(conn);

    let mut full_build_seen = false;
    let rows = run_search(&deps, None, &mut || full_build_seen = true).unwrap();
    assert!(
        full_build_seen,
        "an older schema version must be a full build"
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].last_prompt.as_deref(), Some("newest prompt"));

    // Converged: the following search is an ordinary diff catch-up.
    let mut second_full_build = false;
    run_search(&deps, None, &mut || second_full_build = true).unwrap();
    assert!(!second_full_build);
}

#[test]
fn a_previous_schema_index_holding_a_conversation_without_a_human_utterance_drops_it() {
    // An index written by the previous schema (version 3) registered every
    // file as a conversation. The version mismatch rebuilds it in full, and
    // the rebuild leaves the utterance-less file out (§4.6 "index contents").
    let fx = Fixture::new();
    fx.write_transcript("slug", "ghost", &title_only(), 2_000);
    fx.write_transcript("slug", "real", &simple_conversation("kept", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute_batch(
        "DROP TABLE unregistered_files;
         INSERT INTO conversations(session_id, path, mtime_ns, size, cwd, title, live, updated_at, last_prompt)
             VALUES('ghost', '/Users/example/ghost.jsonl', 0, 0, NULL, 'Named only', 0, 2000, NULL);
         UPDATE meta SET value='3' WHERE key='schema_version';",
    )
    .unwrap();
    drop(conn);
    assert!(run_show(&deps, "ghost").unwrap().is_some());

    let mut full_build_seen = false;
    let ids: Vec<String> = run_search(&deps, None, &mut || full_build_seen = true)
        .unwrap()
        .into_iter()
        .map(|r| r.session_id)
        .collect();
    assert!(
        full_build_seen,
        "an older schema version must be a full build"
    );
    assert_eq!(ids, vec!["real"]);
    assert!(run_show(&deps, "ghost").unwrap().is_none());
    assert_eq!(unregistered_ids(&fx.db_path), vec!["ghost"]);
}

#[test]
fn corrupt_database_file_is_rebuilt_automatically() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug",
        "s1",
        &simple_conversation("after corruption", "ok"),
        1_000,
    );
    fs::create_dir_all(fx.db_path.parent().unwrap()).unwrap();
    fs::write(&fx.db_path, "this is not a sqlite database at all").unwrap();

    let deps = fx.deps();
    let mut full_build_seen = false;
    let rows = run_search(&deps, Some("corruption"), &mut || full_build_seen = true).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(full_build_seen, "corruption recovery must be a full build");
}

// ---------- permissions ----------

#[test]
fn state_dir_is_0700_and_db_file_is_0600() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    let dir_mode = fs::metadata(fx.db_path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(dir_mode & 0o777, 0o700);
    let db_mode = fs::metadata(&fx.db_path).unwrap().permissions().mode();
    assert_eq!(db_mode & 0o777, 0o600);
}

// ---------- flock exclusion and progress relay ----------

#[test]
fn waiting_index_relays_the_holders_progress() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap(); // create the DB + schema

    // Pose as a running builder: hold the lock and record progress.
    let lock_path = lock::lock_path_for(&fx.db_path);
    let held = lock::try_acquire(&lock_path).unwrap().expect("lock free");
    let (mut db, _) = db::open_rw(&fx.db_path).unwrap();
    db.reset_progress(7, true).unwrap(); // done=0 / total=7, full build
    drop(db);

    // A second index (same deps, separate thread) must wait AND relay.
    let (event_tx, event_rx) = std::sync::mpsc::channel::<ProgressEvent>();
    let projects = fx.projects.clone();
    let sessions = fx.sessions.clone();
    let db_path = fx.db_path.clone();
    let waiter = std::thread::spawn(move || {
        let deps = Deps {
            projects_dir: projects,
            sessions_dir: sessions,
            db_path,
            probe: Box::new(FakeProbe { live: vec![] }),
            home_dir: Some("/Users/example".to_string()),
        };
        run_index(&deps, &mut |e| {
            let _ = event_tx.send(e);
        })
    });

    // Expect the relayed progress of the fake builder while the lock is
    // still held (generous deadline; poll cadence is 250ms).
    let mut relayed = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if let Ok(e) = event_rx.recv_timeout(Duration::from_millis(100)) {
            relayed.push(e);
            if relayed.contains(&ProgressEvent::Progress { done: 0, total: 7 }) {
                break;
            }
        }
    }
    assert!(
        relayed.contains(&ProgressEvent::Start {
            total: 7,
            full_build: true
        }),
        "expected a relayed start, got {relayed:?}"
    );
    assert!(
        relayed.contains(&ProgressEvent::Progress { done: 0, total: 7 }),
        "expected relayed progress, got {relayed:?}"
    );

    drop(held); // hand over the lock
    waiter.join().unwrap().unwrap();
    // After the handover the waiter runs its own catch-up: its own
    // (re)start line and final done must have arrived too.
    let mut rest: Vec<ProgressEvent> = event_rx.try_iter().collect();
    let mut all = relayed;
    all.append(&mut rest);
    assert!(
        matches!(all.last(), Some(ProgressEvent::Done { .. })),
        "expected a final done event, got {all:?}"
    );
}

// ---------- full_build flag on `start` (§4.4) ----------

fn first_start(deps: &Deps) -> ProgressEvent {
    let mut events = Vec::new();
    run_index(deps, &mut |e| events.push(e)).unwrap();
    *events
        .iter()
        .find(|e| matches!(e, ProgressEvent::Start { .. }))
        .expect("a start event")
}

#[test]
fn first_build_start_is_a_full_build() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    assert_eq!(
        first_start(&fx.deps()),
        ProgressEvent::Start {
            total: 1,
            full_build: true
        }
    );
}

#[test]
fn incremental_catch_up_start_is_not_a_full_build() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    // One changed and one new transcript: a non-zero total, still an
    // incremental catch-up.
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "more"), 2_000);
    fx.write_transcript("slug", "s2", &simple_conversation("another", "ok"), 3_000);
    assert_eq!(
        first_start(&deps),
        ProgressEvent::Start {
            total: 2,
            full_build: false
        }
    );
    // Nothing changed: total 0, not a full build either.
    assert_eq!(
        first_start(&deps),
        ProgressEvent::Start {
            total: 0,
            full_build: false
        }
    );
}

#[test]
fn schema_mismatch_rebuild_start_is_a_full_build() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute(
        "UPDATE meta SET value='999999' WHERE key='schema_version'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        first_start(&deps),
        ProgressEvent::Start {
            total: 1,
            full_build: true
        }
    );
}

#[test]
fn corruption_recovery_start_is_a_full_build() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    fs::create_dir_all(fx.db_path.parent().unwrap()).unwrap();
    fs::write(&fx.db_path, "this is not a sqlite database at all").unwrap();
    assert_eq!(
        first_start(&fx.deps()),
        ProgressEvent::Start {
            total: 1,
            full_build: true
        }
    );
}

#[test]
fn relayed_start_carries_the_builders_incremental_flag() {
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();

    // Pose as an incremental builder holding the lock.
    let lock_path = lock::lock_path_for(&fx.db_path);
    let held = lock::try_acquire(&lock_path).unwrap().expect("lock free");
    let (mut db, _) = db::open_rw(&fx.db_path).unwrap();
    db.reset_progress(3, false).unwrap();
    drop(db);

    let (event_tx, event_rx) = std::sync::mpsc::channel::<ProgressEvent>();
    let projects = fx.projects.clone();
    let sessions = fx.sessions.clone();
    let db_path = fx.db_path.clone();
    let waiter = std::thread::spawn(move || {
        let deps = Deps {
            projects_dir: projects,
            sessions_dir: sessions,
            db_path,
            probe: Box::new(FakeProbe { live: vec![] }),
            home_dir: Some("/Users/example".to_string()),
        };
        run_index(&deps, &mut |e| {
            let _ = event_tx.send(e);
        })
    });

    let mut relayed = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if let Ok(e) = event_rx.recv_timeout(Duration::from_millis(100)) {
            relayed.push(e);
            if matches!(e, ProgressEvent::Start { .. }) {
                break;
            }
        }
    }
    assert_eq!(
        relayed.first(),
        Some(&ProgressEvent::Start {
            total: 3,
            full_build: false
        }),
        "got {relayed:?}"
    );
    drop(held);
    waiter.join().unwrap().unwrap();
}

#[test]
fn relay_reads_a_missing_flag_as_incremental() {
    // A meta table with counters but no full_build flag (written by a
    // builder that predates the flag) reads as an incremental build.
    let fx = Fixture::new();
    fx.write_transcript("slug", "s1", &simple_conversation("hello", "ok"), 1_000);
    let deps = fx.deps();
    run_index(&deps, &mut |_| {}).unwrap();
    let conn = rusqlite::Connection::open(&fx.db_path).unwrap();
    conn.execute("DELETE FROM meta WHERE key='progress_full_build'", [])
        .unwrap();
    drop(conn);
    let progress = db::open_ro(&fx.db_path).unwrap().read_progress().unwrap();
    assert!(!progress.full_build);
}

// ---------- deps wiring sanity ----------

#[test]
fn same_session_id_under_two_slugs_keeps_the_newer_file() {
    let fx = Fixture::new();
    fx.write_transcript(
        "slug-a",
        "dup",
        &simple_conversation("older variant", "ok"),
        1_000,
    );
    fx.write_transcript(
        "slug-b",
        "dup",
        &simple_conversation("newer variant", "ok"),
        2_000,
    );
    let deps = fx.deps();
    assert_eq!(search_ids(&deps, Some("newer")), vec!["dup"]);
    assert!(search_ids(&deps, Some("older")).is_empty());
    assert_eq!(search_ids(&deps, None), vec!["dup"]); // exactly one row
}
