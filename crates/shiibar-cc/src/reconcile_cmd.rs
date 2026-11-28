//! `shiibar-cc reconcile` (DESIGN.md §4.4): ask the daemon to run one
//! reconcile round (`{"cmd":"reconcile"}`, §4.2) and report the round's
//! status. The daemon gathers and applies; this command runs no `claude`,
//! `ps` or `osascript` itself.

use crate::daemon;
use crate::exitcode;
use shiibar_cc_proto::{ReconcileResponse, ReconcileStatus, Request};
use std::path::Path;

/// Runs the request round trip. Exit codes (§4.4):
/// - 0: the round completed — including an incomplete one (reported on
///   stderr, informational: pruning was skipped that round).
/// - 1: daemon unreachable, no valid response, or the round's gather
///   failed (`error` is not null).
/// - 3: some terminal's Automation (TCC) permission is denied
///   (`permission_denied` is not empty). The other terminals' results were
///   still applied by the daemon (§3.5).
pub fn run_reconcile(socket_path: &Path) -> (i32, Option<String>) {
    match daemon::request::<ReconcileResponse>(socket_path, &Request::Reconcile, "shiibar-cc reconcile") {
        Ok(resp) => outcome(&resp.reconcile),
        Err(f) => (f.exit_code, Some(f.message)),
    }
}

fn outcome(status: &ReconcileStatus) -> (i32, Option<String>) {
    if let Some(error) = &status.error {
        return (exitcode::ERROR, Some(format!("shiibar-cc reconcile: the gather failed: {error}")));
    }
    if !status.permission_denied.is_empty() {
        return (
            exitcode::TCC_DENIED,
            Some(format!(
                "shiibar-cc reconcile: osascript automation permission is denied for {} \
                 (System Settings > Privacy & Security > Automation); the other scans were applied \
                 without pruning",
                status.permission_denied.join(", ")
            )),
        );
    }
    if !status.complete {
        return (
            exitcode::OK,
            Some(
                "shiibar-cc reconcile: a terminal or ps scan was incomplete; pruning was skipped this \
                 round (adds/updates still applied)"
                    .to_string(),
            ),
        );
    }
    (exitcode::OK, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-shot stand-in for the daemon: accepts one connection, records
    /// the request line, and answers with `response`.
    fn fake_daemon(socket: &Path, response: &'static str) -> std::thread::JoinHandle<String> {
        use std::io::{BufRead as _, BufReader, Write as _};
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            (&stream).write_all(response.as_bytes()).unwrap();
            line
        })
    }

    fn run_against(response: &'static str) -> (i32, Option<String>, String) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shiibar-ccd.sock");
        let daemon = fake_daemon(&socket, response);
        let (code, err) = run_reconcile(&socket);
        (code, err, daemon.join().unwrap())
    }

    #[test]
    fn sends_the_bare_reconcile_request() {
        let (_, _, sent) = run_against(
            "{\"ok\":true,\"reconcile\":{\"complete\":true,\"permission_denied\":[],\"error\":null,\"finished_at\":1}}\n",
        );
        assert_eq!(sent.trim_end(), r#"{"cmd":"reconcile"}"#);
    }

    #[test]
    fn exits_0_silently_after_a_complete_round() {
        let (code, err, _) = run_against(
            "{\"ok\":true,\"reconcile\":{\"complete\":true,\"permission_denied\":[],\"error\":null,\"finished_at\":1}}\n",
        );
        assert_eq!(code, exitcode::OK);
        assert!(err.is_none());
    }

    #[test]
    fn exits_0_with_a_note_after_an_incomplete_round() {
        let (code, err, _) = run_against(
            "{\"ok\":true,\"reconcile\":{\"complete\":false,\"permission_denied\":[],\"error\":null,\"finished_at\":1}}\n",
        );
        assert_eq!(code, exitcode::OK);
        assert!(err.unwrap().contains("pruning was skipped"));
    }

    #[test]
    fn exits_3_naming_the_denied_terminals() {
        let (code, err, _) = run_against(
            "{\"ok\":true,\"reconcile\":{\"complete\":false,\"permission_denied\":[\"iterm2\",\"ghostty\"],\"error\":null,\"finished_at\":1}}\n",
        );
        assert_eq!(code, exitcode::TCC_DENIED);
        let err = err.unwrap();
        assert!(err.contains("automation permission"), "{err}");
        assert!(err.contains("iterm2, ghostty"), "{err}");
    }

    #[test]
    fn exits_1_when_the_gather_failed() {
        let (code, err, _) = run_against(
            "{\"ok\":true,\"reconcile\":{\"complete\":false,\"permission_denied\":[],\"error\":\"claude agents could not be run: not found\",\"finished_at\":1}}\n",
        );
        assert_eq!(code, exitcode::ERROR);
        assert!(err.unwrap().contains("claude agents could not be run"));
    }

    #[test]
    fn exits_1_on_an_error_response() {
        let (code, err, _) = run_against("{\"ok\":false,\"error\":\"reconcile round did not complete\"}\n");
        assert_eq!(code, exitcode::ERROR);
        assert!(err.is_some());
    }

    #[test]
    fn exits_1_when_the_daemon_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let (code, err) = run_reconcile(&dir.path().join("no-socket"));
        assert_eq!(code, exitcode::ERROR);
        assert_eq!(err.as_deref(), Some(daemon::DAEMON_NOT_RUNNING));
    }
}
