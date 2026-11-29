//! `shiibar-cc subscribe [--json]` (DESIGN.md §4.4): stream the `subscribe`
//! events (§4.2) to stdout, one event per line in the order received, until
//! the daemon closes the connection or stdout can't be written. `--json`
//! forwards each wire line verbatim; the default text form starts each line
//! with the event name and separates the values with spaces.
//!
//! The request carries `exclude_pid` (§4.2): the pid of the first ancestor
//! with a controlling terminal, found by the same ancestor walk the hook
//! uses (§4.1). Run from a Claude Code session's Bash tool, that is the
//! session's own `claude` process, so the session's own events are left
//! out (§4.4). Run from a terminal, it is this `shiibar-cc` process itself
//! (the walk starts here and it has the terminal), which no entry has as
//! its pid, so nothing is left out.

use crate::daemon::{self, Failure};
use crate::exitcode;
use shiibar_cc_client::ClientError;
use shiibar_cc_client::connection::Subscription;
use shiibar_cc_client::label::format_cwd_label_with_home;
use shiibar_cc_proto::session::ControllingProcess;
use shiibar_cc_proto::{RemovalReason, ReconcileStatus, SubscribeEvent, codec};
use std::io::Write;
use std::path::Path;

const PREFIX: &str = "shiibar-cc subscribe";

/// Writes each event to `out` and returns the exit code and stderr line.
/// Every way this ends is exit 1: the stream has no end of its own. A failed
/// connection is the daemon not running (§4.4). A stdout that can't be
/// written ends it without a message, since the reader that closed the pipe
/// (`| head`, for one) is gone and the reason is not an error to report.
/// `walk` is the ancestor walk (§4.1) whose pid is sent as `exclude_pid`;
/// a walk that finds no controlling terminal sends none.
pub fn run_subscribe(
    socket_path: &Path,
    json: bool,
    walk: impl FnOnce() -> Option<ControllingProcess>,
    mut out: impl Write,
) -> (i32, Option<String>) {
    let home = std::env::var("HOME").ok();
    let exclude_pid = walk().map(|process| process.pid);
    let mut sub = match Subscription::open(socket_path, exclude_pid) {
        Ok(s) => s,
        Err(e) => return report(daemon::failure(PREFIX, e)),
    };

    loop {
        let line = match sub.next_line(None) {
            Ok(Some(line)) => line,
            Ok(None) => unreachable!("no deadline was set, so next_line never times out"),
            Err(e) => return report(daemon::failure(PREFIX, e)),
        };
        let output = if json {
            // Forwarded as received: a line this build can't decode (an
            // unknown event or field) still reaches the reader (§4.4).
            if line.ends_with('\n') { line } else { format!("{line}\n") }
        } else {
            match format_text_line(&line, home.as_deref()) {
                Ok(text) => format!("{text}\n"),
                Err(e) => return report(daemon::failure(PREFIX, e)),
            }
        };
        if out.write_all(output.as_bytes()).and_then(|()| out.flush()).is_err() {
            return (exitcode::ERROR, None);
        }
    }
}

fn report(failure: Failure) -> (i32, Option<String>) {
    (failure.exit_code, Some(failure.message))
}

/// One wire event line as its text line (§4.4), without the newline. `home`
/// is the home directory the cwd label is computed against (as in `list`).
fn format_text_line(line: &str, home: Option<&str>) -> Result<String, ClientError> {
    let invalid = |e: serde_json::Error| ClientError::Protocol(format!("invalid subscribe event: {e}"));
    let event: SubscribeEvent = codec::decode_line(line).map_err(invalid)?;
    // The wire strings, for the values this build may not know: an unknown
    // event's name, and a status or removal reason that decodes to `Unknown`
    // is printed as sent rather than as this build's fallback.
    let raw: serde_json::Value = codec::decode_line(line).map_err(invalid)?;
    let raw_str = |pointer: &str, fallback: &str| -> String {
        raw.pointer(pointer).and_then(|v| v.as_str()).unwrap_or(fallback).to_string()
    };

    let mut parts: Vec<String> = Vec::new();
    match event {
        SubscribeEvent::Snapshot { agents, reconcile, marks } => {
            parts.push("snapshot".to_string());
            parts.push(format!("agents={}", agents.len()));
            parts.push(format!("starred={}", marks.starred.len()));
            parts.push(format!("archived={}", marks.archived.len()));
            push_reconcile(&mut parts, reconcile.as_ref());
        }
        SubscribeEvent::MarksChanged { starred, archived } => {
            parts.push("marks_changed".to_string());
            parts.push(format!("starred={}", starred.len()));
            parts.push(format!("archived={}", archived.len()));
        }
        SubscribeEvent::StatusChanged { agent } => {
            parts.push("status_changed".to_string());
            parts.push(normalize(&agent.target));
            parts.push(normalize(&raw_str("/agent/status", "unknown")));
            parts.push(format!("unreviewed={}", agent.unreviewed));
            // Last, since a label may contain spaces; an empty label (cwd
            // `/`) adds nothing rather than a trailing space.
            let label = normalize(&format_cwd_label_with_home(&agent.cwd, home));
            if !label.is_empty() {
                parts.push(label);
            }
        }
        SubscribeEvent::AgentRemoved { target, reason, to } => {
            parts.push("agent_removed".to_string());
            parts.push(normalize(&target));
            parts.push(normalize(&raw_str("/reason", "unknown")));
            if reason == RemovalReason::Rekey
                && let Some(to) = to
            {
                parts.push(format!("to={}", normalize(&to)));
            }
        }
        SubscribeEvent::ReconcileStatus { reconcile } => {
            parts.push("reconcile_status".to_string());
            push_reconcile(&mut parts, Some(&reconcile));
        }
        SubscribeEvent::Unknown => parts.push(normalize(&raw_str("/event", "unknown"))),
    }
    Ok(parts.join(" "))
}

/// The `<reconcile>` values (§4.4): `reconcile=none` before a completed
/// round, else `complete=`, then `permission_denied=` when non-empty, then
/// `error=` when not null — last, since the reason may contain spaces.
fn push_reconcile(parts: &mut Vec<String>, reconcile: Option<&ReconcileStatus>) {
    let Some(r) = reconcile else {
        parts.push("reconcile=none".to_string());
        return;
    };
    parts.push(format!("complete={}", r.complete));
    if !r.permission_denied.is_empty() {
        let prefixes: Vec<String> = r.permission_denied.iter().map(|p| normalize(p)).collect();
        parts.push(format!("permission_denied={}", prefixes.join(",")));
    }
    if let Some(error) = &r.error {
        parts.push(format!("error={}", normalize(error)));
    }
}

/// Keep one event on one line: newlines and runs of whitespace inside a
/// value become a single space.
fn normalize(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_daemon_it_is_exit_1_with_the_daemon_message() {
        let dir = tempfile::tempdir().unwrap();
        for json in [false, true] {
            let mut out = Vec::new();
            let (code, message) = run_subscribe(&dir.path().join("no-such-socket"), json, || None, &mut out);
            assert_eq!(code, exitcode::ERROR);
            assert_eq!(message.as_deref(), Some(daemon::DAEMON_NOT_RUNNING));
            assert!(out.is_empty());
        }
    }

    /// A stand-in for the daemon: accepts one connection, records the
    /// request line, writes `lines` and closes the connection.
    fn fake_daemon(socket: &Path, lines: &'static str) -> std::thread::JoinHandle<String> {
        use std::io::{BufRead as _, BufReader};
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            (&stream).write_all(lines.as_bytes()).unwrap();
            line
        })
    }

    /// Runs `subscribe` against a fake daemon sending `lines`, with an
    /// ancestor walk that finds no controlling terminal; the request sent,
    /// the exit code, the stderr line and stdout.
    fn run_against(lines: &'static str, json: bool) -> (String, i32, Option<String>, String) {
        run_against_with_walk(lines, json, None)
    }

    /// `run_against` with the ancestor walk's result injected.
    fn run_against_with_walk(
        lines: &'static str,
        json: bool,
        walk: Option<ControllingProcess>,
    ) -> (String, i32, Option<String>, String) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shiibar-ccd.sock");
        let daemon = fake_daemon(&socket, lines);
        let mut out = Vec::new();
        let (code, err) = run_subscribe(&socket, json, || walk, &mut out);
        (daemon.join().unwrap(), code, err, String::from_utf8(out).unwrap())
    }

    fn text(line: &str) -> String {
        format_text_line(line, Some("/Users/example")).unwrap()
    }

    #[test]
    fn without_a_controlling_process_the_request_has_no_exclude_pid() {
        let (sent, _, _, _) = run_against("", false);
        assert_eq!(sent.trim_end(), r#"{"cmd":"subscribe"}"#);
    }

    #[test]
    fn the_ancestor_walk_pid_is_sent_as_exclude_pid_in_both_forms() {
        // The first ancestor with a controlling terminal: the `claude`
        // process when run from a session's Bash tool (§4.1/§4.4).
        for json in [false, true] {
            let walk = Some(ControllingProcess { pid: 48213, tty: "/dev/ttys005".into() });
            let (sent, _, _, _) = run_against_with_walk("", json, walk);
            assert_eq!(sent.trim_end(), r#"{"cmd":"subscribe","exclude_pid":48213}"#, "json={json}");
        }
    }

    #[test]
    fn snapshot_before_a_completed_round_says_reconcile_none() {
        assert_eq!(
            text(r#"{"event":"snapshot","agents":[],"reconcile":null}"#),
            "snapshot agents=0 starred=0 archived=0 reconcile=none"
        );
    }

    #[test]
    fn snapshot_counts_the_agents_and_shows_a_complete_round() {
        let line = r#"{"event":"snapshot","agents":[
            {"target":"iterm2:A","status":"idle","unreviewed":false,"session_id":"s","cwd":"/opt/example/a","since":1,"last_seen":1},
            {"target":"iterm2:B","status":"working","unreviewed":false,"session_id":"s","cwd":"/opt/example/b","since":1,"last_seen":1}],
            "reconcile":{"complete":true,"permission_denied":[],"error":null,"finished_at":5}}"#
            .replace('\n', "");
        assert_eq!(text(&line), "snapshot agents=2 starred=0 archived=0 complete=true");
    }

    #[test]
    fn reconcile_status_lists_the_denied_prefixes_then_the_error() {
        assert_eq!(
            text(
                r#"{"event":"reconcile_status","reconcile":{"complete":false,"permission_denied":["iterm2","ghostty"],"error":"osascript  failed\nbadly","finished_at":5}}"#
            ),
            "reconcile_status complete=false permission_denied=iterm2,ghostty error=osascript failed badly"
        );
        assert_eq!(
            text(r#"{"event":"reconcile_status","reconcile":{"complete":false,"permission_denied":[],"error":"claude agents could not be run: x","finished_at":5}}"#),
            "reconcile_status complete=false error=claude agents could not be run: x"
        );
        assert_eq!(
            text(r#"{"event":"reconcile_status","reconcile":{"complete":false,"permission_denied":["apple-terminal"],"error":null,"finished_at":5}}"#),
            "reconcile_status complete=false permission_denied=apple-terminal"
        );
    }

    #[test]
    fn status_changed_ends_with_the_cwd_label_spaces_included() {
        assert_eq!(
            text(
                r#"{"event":"status_changed","agent":{"target":"iterm2:A","status":"waiting","unreviewed":true,"session_id":"s","cwd":"/Users/example/src/my  project","since":1,"last_seen":1}}"#
            ),
            "status_changed iterm2:A waiting unreviewed=true src/my project"
        );
        assert_eq!(
            text(
                r#"{"event":"status_changed","agent":{"target":"process:42","status":"idle","unreviewed":false,"session_id":"s","cwd":"/opt/example/line\nbreak","since":1,"last_seen":1}}"#
            ),
            "status_changed process:42 idle unreviewed=false example/line break"
        );
    }

    #[test]
    fn status_changed_with_an_empty_label_has_no_trailing_space() {
        assert_eq!(
            text(
                r#"{"event":"status_changed","agent":{"target":"iterm2:A","status":"working","unreviewed":false,"session_id":"s","cwd":"/","since":1,"last_seen":1}}"#
            ),
            "status_changed iterm2:A working unreviewed=false"
        );
    }

    #[test]
    fn status_changed_prints_an_unknown_status_as_sent() {
        assert_eq!(
            text(
                r#"{"event":"status_changed","agent":{"target":"iterm2:A","status":"pondering","unreviewed":false,"session_id":"s","cwd":"/opt/example/a","since":1,"last_seen":1}}"#
            ),
            "status_changed iterm2:A pondering unreviewed=false example/a"
        );
    }

    #[test]
    fn agent_removed_shows_the_reason_and_the_new_target_of_a_rekey() {
        assert_eq!(
            text(r#"{"event":"agent_removed","target":"iterm2:A","reason":"session_end"}"#),
            "agent_removed iterm2:A session_end"
        );
        assert_eq!(
            text(r#"{"event":"agent_removed","target":"process:42","reason":"rekey","to":"iterm2:B"}"#),
            "agent_removed process:42 rekey to=iterm2:B"
        );
        assert_eq!(
            text(r#"{"event":"agent_removed","target":"iterm2:A","reason":"evicted"}"#),
            "agent_removed iterm2:A evicted"
        );
    }

    #[test]
    fn snapshot_and_marks_changed_count_the_starred_and_archived_lists() {
        assert_eq!(
            text(r#"{"event":"snapshot","agents":[],"reconcile":null,"marks":{"starred":["a","b"],"archived":["c"]}}"#),
            "snapshot agents=0 starred=2 archived=1 reconcile=none"
        );
        assert_eq!(
            text(r#"{"event":"marks_changed","starred":["a"],"archived":[]}"#),
            "marks_changed starred=1 archived=0"
        );
    }

    #[test]
    fn an_unknown_event_is_its_name_alone() {
        assert_eq!(text(r#"{"event":"future_event","foo":"bar"}"#), "future_event");
    }

    #[test]
    fn text_form_prints_one_line_per_event_and_ends_with_exit_1_on_close() {
        let (_, code, err, out) = run_against(
            concat!(
                "{\"event\":\"snapshot\",\"agents\":[],\"reconcile\":null}\n",
                "{\"event\":\"future_event\"}\n",
                "{\"event\":\"agent_removed\",\"target\":\"iterm2:A\",\"reason\":\"remove\"}\n",
            ),
            false,
        );
        assert_eq!(
            out,
            "snapshot agents=0 starred=0 archived=0 reconcile=none\nfuture_event\nagent_removed iterm2:A remove\n"
        );
        assert_eq!(code, exitcode::ERROR);
        assert!(err.unwrap().starts_with("shiibar-cc subscribe: "));
    }

    #[test]
    fn text_form_is_exit_1_on_a_line_that_is_not_an_event() {
        let (_, code, err, out) = run_against("not json\n", false);
        assert!(out.is_empty());
        assert_eq!(code, exitcode::ERROR);
        assert!(err.unwrap().starts_with("shiibar-cc subscribe: invalid subscribe event"));
    }

    #[test]
    fn json_form_forwards_each_line_as_received() {
        const LINES: &str = concat!(
            "{\"event\":\"snapshot\",\"agents\":[],\"reconcile\":null,\"future_field\":[1, 2]}\n",
            "{\"event\":\"future_event\",\"foo\":\"bar\"}\n",
            "{ \"event\" : \"agent_removed\", \"target\":\"iterm2:A\",\"reason\":\"remove\"}\n",
        );
        let (_, code, err, out) = run_against(LINES, true);
        assert_eq!(out, LINES, "{err:?}");
        assert_eq!(code, exitcode::ERROR);
        assert!(err.unwrap().starts_with("shiibar-cc subscribe: "));
    }
}
