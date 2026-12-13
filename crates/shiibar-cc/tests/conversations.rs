//! `shiibar-cc conversations` against a daemon (DESIGN.md §4.4): the
//! compiled binary's exit codes and JSON shapes, with the conversations run
//! by an in-process daemon whose transcripts, pid registry and index all
//! live in a temp dir. The daemon here has no index warming, so every index
//! build in a test is the one the test asks for.

use shiibar_ccd::clock::SystemClock;
use shiibar_ccd::conversations::Deps;
use shiibar_ccd::conversations::live::LivenessProbe;
use shiibar_ccd::conversations::service::ConversationsService;
use shiibar_ccd::core::Core;
use shiibar_ccd::doctor::{DoctorEnv, SpacesSettingReader};
use shiibar_ccd::gather::GatherResult;
use shiibar_ccd::logging::{Level, Logger};
use shiibar_ccd::paths::StateDir;
use shiibar_ccd::reconcile::{Gatherer, Reconciler, Sleeper};
use shiibar_ccd::server::{self, Services};
use shiibar_ccd::terminal::{AppleScriptOutput, AppleScriptRunner};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---------- an in-process daemon over a temp home ----------

/// A failed gather: no reconcile round changes anything.
struct NoGather;

impl Gatherer for NoGather {
    fn gather(&self) -> GatherResult {
        GatherResult {
            complete: false,
            sessions: Vec::new(),
            permission_denied: Vec::new(),
            error: Some("no gather in these tests".to_string()),
        }
    }
}

/// Timers that never fire.
struct NeverSleeper;

impl Sleeper for NeverSleeper {
    fn sleep(&self, _duration: Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
}

/// Fails every script: no conversation command reaches a terminal.
struct NoTerminal;

impl AppleScriptRunner for NoTerminal {
    fn run(&self, _script: &str) -> std::io::Result<AppleScriptOutput> {
        Err(std::io::Error::other("no terminal in tests"))
    }
}

/// No process is live.
struct NoLiveness;

impl LivenessProbe for NoLiveness {
    fn is_live_claude(&self, _pid: i32) -> bool {
        false
    }
}

struct NoSpaces;

impl SpacesSettingReader for NoSpaces {
    fn read(&self) -> Option<String> {
        None
    }
}

/// Serve the daemon for `home` (state dir `home/state`, transcripts under
/// `home/.claude`) on a thread of its own until the test process ends.
fn start_daemon(home: &Path) {
    let state_dir = StateDir::new(home.join("state"));
    let claude = home.join(".claude");
    let sock_path = state_dir.socket();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        rt.block_on(async move {
            let listener = server::bind(&state_dir).await.expect("bind in a temp dir");
            let (events_tx, _rx) = tokio::sync::broadcast::channel(shiibar_ccd::core::BROADCAST_CAPACITY);
            let core = Core::load(&state_dir, Arc::new(SystemClock), Logger::new(Level::Error), events_tx)
                .expect("Core::load");
            let core = Arc::new(Mutex::new(core));
            let shutdown = Arc::new(tokio::sync::Notify::new());
            let reconciler =
                Reconciler::new(core.clone(), Arc::new(NoGather), Arc::new(SystemClock), Logger::new(Level::Error));
            reconciler.start(Arc::new(NeverSleeper), shutdown.clone());
            let services = Arc::new(Services {
                reconciler,
                terminal: Arc::new(NoTerminal),
                conversations: ConversationsService::new(
                    Deps {
                        projects_dir: claude.join("projects"),
                        sessions_dir: claude.join("sessions"),
                        db_path: state_dir.conversations_db(),
                        probe: Box::new(NoLiveness),
                        home_dir: Some("/Users/example".to_string()),
                    },
                    Logger::new(Level::Error),
                ),
                doctor: Arc::new(DoctorEnv {
                    socket_path: state_dir.socket(),
                    settings_path: claude.join("settings.json"),
                    path_env: None,
                    spaces_reader: Box::new(NoSpaces),
                }),
                logger: Logger::new(Level::Error),
            });
            let _ = ready_tx.send(());
            server::serve(listener, core, services, shutdown, state_dir.socket()).await;
        });
    });
    ready_rx.recv_timeout(Duration::from_secs(5)).expect("daemon started");
    assert!(sock_path.exists());
}

// ---------- fixtures ----------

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

fn line_from(kind: &str, uuid: &str, parent: Option<&str>, text: &str, entrypoint: &str) -> String {
    let line = match kind {
        "user" => user_line(uuid, parent, text),
        _ => assistant_line(uuid, parent, text),
    };
    let mut value: serde_json::Value = serde_json::from_str(&line).unwrap();
    value["entrypoint"] = serde_json::Value::String(entrypoint.to_string());
    value.to_string()
}

fn sdk_cli_conversation(question: &str) -> Vec<String> {
    vec![
        r#"{"type":"queue-operation","operation":"enqueue","sessionId":"x"}"#.to_string(),
        line_from("user", "u1", None, question, "sdk-cli"),
        line_from("assistant", "a1", Some("u1"), "scripted answer", "sdk-cli"),
    ]
}

// ---------- black-box binary contract (exit codes + JSON shapes) ----------

struct BinOutput {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run the compiled `shiibar-cc conversations ...` against the daemon of
/// `home` (see `start_daemon`).
fn run_binary(home: &Path, args: &[&str]) -> BinOutput {
    let out = Command::new(env!("CARGO_BIN_EXE_shiibar-cc"))
        .arg("conversations")
        .args(args)
        .env("HOME", home)
        .env("SHIIBAR_CC_STATE_DIR", home.join("state"))
        .output()
        .expect("spawn shiibar-cc");
    BinOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn write_home_transcript(home: &Path, session_id: &str, lines: &[String]) {
    let dir = home.join(".claude/projects/-Users-example-project");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{session_id}.jsonl")), lines.join("\n")).unwrap();
}

#[test]
fn binary_search_json_has_the_contract_fields() {
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(
        home.path(),
        "abc-123",
        &[
            user_line("u1", None, "find this marker"),
            assistant_line("a1", Some("u1"), "ok"),
            user_line("u2", Some("a1"), "the last prompt\nsecond line"),
        ],
    );
    let out = run_binary(home.path(), &["search", "marker", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    let conv = &v["conversations"][0];
    assert_eq!(conv["session_id"], "abc-123");
    assert_eq!(conv["cwd"], "/Users/example/project");
    assert!(conv["title"].is_string());
    assert!(conv["updated_at"].is_i64());
    assert_eq!(conv["live"], false);
    // §4.4: head (first line) of the LAST human utterance.
    assert_eq!(conv["last_prompt"], "the last prompt");
    // §4.4: the latest occurrence of a term in the messages.
    assert_eq!(conv["excerpt"], "find this marker");

    // Browse has no excerpt: the key is left out.
    let out = run_binary(home.path(), &["search", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    assert!(v["conversations"][0].get("excerpt").is_none());
}

#[test]
fn binary_search_and_show_leave_out_a_transcript_without_a_human_utterance() {
    // §4.4 / §4.6 "index contents": a file without a human utterance is
    // not a conversation — absent from search, exit 2 from show.
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(
        home.path(),
        "no-prompt",
        &[
            r#"{"type":"ai-title","aiTitle":"Only a title","sessionId":"no-prompt"}"#.to_string(),
            assistant_line("a1", None, "an answer without any prompt"),
        ],
    );
    write_home_transcript(
        home.path(),
        "with-prompt",
        &simple_conversation("a real prompt", "ok"),
    );
    let out = run_binary(home.path(), &["search", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    let ids: Vec<&str> = v["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["with-prompt"]);

    let missing = run_binary(home.path(), &["show", "no-prompt", "--json"]);
    assert_eq!(missing.code, 2);
    assert!(!missing.stderr.is_empty());
}

#[test]
fn binary_search_and_show_leave_out_a_transcript_driven_only_by_sdk_cli() {
    // §4.4 / §4.6 "index contents": a `claude -p` transcript is not a
    // conversation — absent from search, exit 2 from show.
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(home.path(), "scripted", &sdk_cli_conversation("a scripted prompt"));
    write_home_transcript(
        home.path(),
        "with-prompt",
        &simple_conversation("a real prompt", "ok"),
    );
    for args in [&["search", "--json"][..], &["search", "prompt", "--json"][..]] {
        let out = run_binary(home.path(), args);
        assert_eq!(out.code, 0, "stderr: {}", out.stderr);
        let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
        let ids: Vec<&str> = v["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["session_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["with-prompt"], "{args:?}");
    }

    let missing = run_binary(home.path(), &["show", "scripted", "--json"]);
    assert_eq!(missing.code, 2);
    assert!(!missing.stderr.is_empty());
    let unknown = run_binary(home.path(), &["show", "no-such-id", "--json"]);
    assert_eq!(unknown.code, 2);
    assert_eq!(missing.stdout, unknown.stdout);
}

#[test]
fn binary_search_one_character_query_exits_0() {
    // "z" occurs in neither the texts nor the indexed cwd.
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(home.path(), "has-z", &simple_conversation("fizz buzz", "ok"));
    write_home_transcript(home.path(), "no-z", &simple_conversation("a real prompt", "ok"));
    let out = run_binary(home.path(), &["search", "z", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    let ids: Vec<&str> = v["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["has-z"]);
}

#[test]
fn binary_search_zero_matches_exits_0() {
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    let out = run_binary(home.path(), &["search", "nothing-matches", "--json"]);
    assert_eq!(out.code, 0);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    assert_eq!(v["conversations"].as_array().unwrap().len(), 0);
}

#[test]
fn binary_show_json_has_the_contract_fields_and_exit_codes() {
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(
        home.path(),
        "abc-123",
        &simple_conversation("the question", "the answer"),
    );
    // Populate the index (show itself never catches up).
    assert_eq!(run_binary(home.path(), &["index"]).code, 0);

    let out = run_binary(home.path(), &["show", "abc-123", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["cwd", "messages", "session_id", "title", "updated_at"]
    );
    assert_eq!(v["session_id"], "abc-123");
    assert_eq!(v["cwd"], "/Users/example/project");
    assert!(v["title"].is_string());
    assert!(v["updated_at"].is_i64());
    assert_eq!(v["messages"][0]["seq"], 0);
    assert_eq!(v["messages"][0]["role"], "user");
    assert_eq!(v["messages"][0]["text"], "the question");
    assert_eq!(v["messages"][1]["role"], "assistant");

    let missing = run_binary(home.path(), &["show", "no-such-id"]);
    assert_eq!(missing.code, 2);
    assert!(!missing.stderr.is_empty());
}

#[test]
fn binary_show_json_updated_at_equals_the_search_updated_at() {
    // §4.4: show's updated_at is the same value search returns for the
    // same conversation.
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(
        home.path(),
        "abc-123",
        &simple_conversation("the question", "the answer"),
    );
    let search = run_binary(home.path(), &["search", "--json"]);
    assert_eq!(search.code, 0, "stderr: {}", search.stderr);
    let sv: serde_json::Value = serde_json::from_str(search.stdout.trim()).unwrap();
    let searched = sv["conversations"][0]["updated_at"].as_i64().unwrap();

    let show = run_binary(home.path(), &["show", "abc-123", "--json"]);
    assert_eq!(show.code, 0, "stderr: {}", show.stderr);
    let v: serde_json::Value = serde_json::from_str(show.stdout.trim()).unwrap();
    assert_eq!(v["updated_at"].as_i64(), Some(searched));
}

#[test]
fn binary_index_json_streams_events() {
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    write_home_transcript(
        home.path(),
        "abc-123",
        &simple_conversation("hello", "world"),
    );
    let out = run_binary(home.path(), &["index", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let events: Vec<serde_json::Value> = out
        .stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events.first().unwrap()["event"], "start");
    assert_eq!(events.first().unwrap()["total"], 1);
    // First build ever = full build (§4.4).
    assert_eq!(events.first().unwrap()["full_build"], true);
    let last = events.last().unwrap();
    assert_eq!(last["event"], "done");
    assert_eq!(last["indexed"], 1);
    assert_eq!(last["removed"], 0);

    // A second run with a new transcript is an incremental catch-up: the
    // start line carries full_build false even with a non-zero total.
    write_home_transcript(home.path(), "def-456", &simple_conversation("again", "ok"));
    let out = run_binary(home.path(), &["index", "--json"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let first: serde_json::Value =
        serde_json::from_str(out.stdout.lines().next().unwrap()).unwrap();
    assert_eq!(first["event"], "start");
    assert_eq!(first["total"], 1);
    assert_eq!(first["full_build"], false);
}

#[test]
fn binary_usage_errors_exit_1() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(run_binary(home.path(), &[]).code, 1);
    assert_eq!(run_binary(home.path(), &["unknownverb"]).code, 1);
    assert_eq!(run_binary(home.path(), &["show"]).code, 1); // missing id
    assert_eq!(run_binary(home.path(), &["index", "extra"]).code, 1);
}


// ---------- the starred and archived lists (§4.2, §4.4) ----------

/// Register an entry whose session id is `session_id`, as a hook would.
fn register_entry(home: &Path, session_id: &str) {
    use std::io::Write as _;
    let request = shiibar_cc_proto::Request::Hook(shiibar_cc_proto::HookRequest {
        event: shiibar_cc_proto::HookEvent::SessionStart,
        payload: serde_json::json!({
            "session_id": session_id, "cwd": "/Users/example/project",
            "hook_event_name": "SessionStart", "source": "startup"
        }),
        env: shiibar_cc_proto::HookEnv {
            term_program: Some("iTerm.app".into()),
            iterm_session_id: Some("w0t0p0:11111111-1111-1111-1111-111111111111".into()),
            ..Default::default()
        },
        pid: Some(4242),
        tty: Some("/dev/ttys000".into()),
        ts: 1,
    });
    let line = shiibar_cc_proto::codec::encode_line(&request).unwrap();
    let socket = home.join("state/shiibar-ccd.sock");
    let mut stream = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    stream.write_all(line.as_bytes()).unwrap();
    drop(stream);
    // The hook has no response: wait until `list` shows the entry.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let list: shiibar_cc_proto::ListResponse =
            shiibar_cc_client::connection::request(&socket, &shiibar_cc_proto::Request::List).unwrap();
        if list.agents.iter().any(|a| a.session_id == session_id) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the hook never registered an entry");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn listed_ids(out: &BinOutput) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap();
    v["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["session_id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn binary_star_and_archive_change_the_lists_starred_and_archived_print() {
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    for id in ["s1", "s2", "s3"] {
        write_home_transcript(home.path(), id, &simple_conversation(&format!("prompt of {id}"), "ok"));
    }
    for args in [
        &["star", "s1"][..],
        &["star", "s2", "--top"],
        &["star", "s3", "--before", "s1"],
        &["archive", "s2"],
    ] {
        let out = run_binary(home.path(), args);
        assert_eq!((out.code, out.stdout.as_str(), out.stderr.as_str()), (0, "", ""), "{args:?}");
    }
    let starred = run_binary(home.path(), &["starred", "--json"]);
    assert_eq!(starred.code, 0, "stderr: {}", starred.stderr);
    assert_eq!(listed_ids(&starred), ["s3", "s1"]);
    let archived = run_binary(home.path(), &["archived", "--json"]);
    assert_eq!(listed_ids(&archived), ["s2"]);
    let text = run_binary(home.path(), &["starred"]);
    assert_eq!(text.code, 0);
    let lines: Vec<&str> = text.stdout.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("s3") && lines[1].contains("s1"), "{}", text.stdout);

    for args in [&["unstar", "s3"][..], &["unarchive", "s2"], &["unstar", "never-starred"]] {
        assert_eq!(run_binary(home.path(), args).code, 0, "{args:?}");
    }
    assert_eq!(listed_ids(&run_binary(home.path(), &["starred", "--json"])), ["s1"]);
    assert!(listed_ids(&run_binary(home.path(), &["archived", "--json"])).is_empty());
}

#[test]
fn binary_mark_refusals_have_their_exit_codes_and_messages() {
    let home = tempfile::tempdir().unwrap();
    start_daemon(home.path());
    for id in ["s1", "s2", "s3"] {
        write_home_transcript(home.path(), id, &simple_conversation(&format!("prompt of {id}"), "ok"));
    }
    assert_eq!(run_binary(home.path(), &["archive", "s2"]).code, 0);

    let missing = run_binary(home.path(), &["star", "nope"]);
    assert_eq!(missing.code, 2);
    assert_eq!(
        missing.stderr.trim_end(),
        "shiibar-cc conversations star: no conversation with session id 'nope' in the index"
    );
    let not_starred = run_binary(home.path(), &["star", "s1", "--before", "s3"]);
    assert_eq!(not_starred.code, 2);
    assert_eq!(
        not_starred.stderr.trim_end(),
        "shiibar-cc conversations star: no conversation with session id 's1' in the index, or 's3' is not starred"
    );
    assert_eq!(run_binary(home.path(), &["archive", "nope"]).code, 2);

    let archived = run_binary(home.path(), &["star", "s2"]);
    assert_eq!(archived.code, 1);
    assert_eq!(
        archived.stderr.trim_end(),
        "shiibar-cc conversations star: the conversation is archived; unarchive it first"
    );

    register_entry(home.path(), "s3");
    let live = run_binary(home.path(), &["archive", "s3"]);
    assert_eq!(live.code, 1);
    assert_eq!(
        live.stderr.trim_end(),
        "shiibar-cc conversations archive: the conversation is running and can't be archived"
    );

    let usage = run_binary(home.path(), &["star", "s1", "--top", "--bottom"]);
    assert_eq!(usage.code, 1);
    assert!(usage.stderr.starts_with("usage: shiibar-cc conversations star"), "{}", usage.stderr);
}
