//! `shiibar-cc resume --cwd <dir> [--terminal iterm2|apple-terminal|ghostty]
//! [--fork] <session-id>` (DESIGN.md §4.4): ask the daemon to open a new
//! terminal window and resume a past conversation there (the
//! `open_resume_window` request, §4.2). With `--fork`, the command run in
//! the terminal gets `--fork-session` appended, so the conversation
//! continues as a copy under a new session ID and the original is left
//! unchanged (§4.4/§7-6). `cwd`, `session_id` and the terminal are the
//! caller's explicit, exact values — no selector is resolved, and the
//! default terminal is `iterm2`. The daemon checks the cwd (absolute and
//! existing) and the Ghostty version, and its error text is printed after
//! the `shiibar-cc resume:` prefix.

use crate::daemon::{self, Failure};
use crate::exitcode;
use shiibar_cc_proto::{Request, ResumeOutcome, ResumeResponse, TerminalKind};
use std::path::{Path, PathBuf};

pub struct ResumeReport {
    pub exit_code: i32,
    pub message: Option<String>,
}

fn ok() -> ResumeReport {
    ResumeReport {
        exit_code: exitcode::OK,
        message: None,
    }
}

fn err(code: i32, msg: impl Into<String>) -> ResumeReport {
    ResumeReport {
        exit_code: code,
        message: Some(msg.into()),
    }
}

impl From<Failure> for ResumeReport {
    fn from(f: Failure) -> Self {
        err(f.exit_code, f.message)
    }
}

/// Parsed `--cwd <dir> [--terminal <t>] [--fork] <session-id>` arguments. Pure token
/// parsing only — no filesystem access here (the daemon checks that the cwd
/// is absolute and exists, DESIGN.md §4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeArgs {
    pub cwd: PathBuf,
    pub session_id: String,
    /// Which terminal to open in (§4.4). Defaults to `iterm2` when
    /// `--terminal` is omitted.
    pub terminal: TerminalKind,
    /// `--fork` (§4.4): append `--fork-session` to the resume command.
    pub fork: bool,
}

const USAGE: &str = "usage: shiibar-cc resume --cwd <dir> [--terminal iterm2|apple-terminal|ghostty] [--fork] <session-id>";

pub fn parse_resume_args(args: &[String]) -> Result<ResumeArgs, String> {
    let mut cwd: Option<PathBuf> = None;
    let mut session_id: Option<String> = None;
    // §4.4: `--terminal` defaults to iterm2 when omitted.
    let mut terminal = TerminalKind::Iterm2;
    let mut fork = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cwd" => {
                let Some(v) = it.next() else {
                    return Err("shiibar-cc resume: --cwd requires a value".to_string());
                };
                cwd = Some(PathBuf::from(v));
            }
            "--terminal" => {
                let Some(v) = it.next() else {
                    return Err("shiibar-cc resume: --terminal requires a value".to_string());
                };
                terminal = TerminalKind::parse(v).ok_or_else(|| {
                    format!(
                        "shiibar-cc resume: unknown --terminal '{v}' (expected iterm2|apple-terminal|ghostty)"
                    )
                })?;
            }
            "--fork" => fork = true,
            other if session_id.is_none() => session_id = Some(other.to_string()),
            other => {
                return Err(format!("shiibar-cc resume: unexpected argument '{other}'"));
            }
        }
    }

    let Some(cwd) = cwd else {
        return Err(USAGE.to_string());
    };
    let Some(session_id) = session_id else {
        return Err(USAGE.to_string());
    };
    Ok(ResumeArgs {
        cwd,
        session_id,
        terminal,
        fork,
    })
}

/// `resume` (§4.4): send `open_resume_window` and map the answer: opened
/// 0, a TCC denial 3, every error 1.
pub fn run_resume(
    socket_path: &Path,
    cwd: &Path,
    session_id: &str,
    terminal: TerminalKind,
    fork: bool,
) -> ResumeReport {
    // The wire carries the cwd as a string.
    let Some(cwd) = cwd.to_str() else {
        return err(exitcode::ERROR, "shiibar-cc resume: --cwd is not valid UTF-8");
    };
    let req = Request::OpenResumeWindow {
        cwd: cwd.to_string(),
        session_id: session_id.to_string(),
        terminal,
        fork,
    };
    match daemon::request::<ResumeResponse>(socket_path, &req, "shiibar-cc resume") {
        Ok(resp) => resume_report(resp),
        Err(f) => f.into(),
    }
}

fn resume_report(resp: ResumeResponse) -> ResumeReport {
    match resp.resume {
        ResumeOutcome::Opened => ok(),
        ResumeOutcome::PermissionDenied => err(
            exitcode::TCC_DENIED,
            format!(
                "shiibar-cc resume: {}",
                resp.message
                    .as_deref()
                    .unwrap_or("osascript automation permission for the terminal is denied")
            ),
        ),
        ResumeOutcome::Unknown => err(exitcode::ERROR, "shiibar-cc resume: unexpected answer from shiibar-ccd"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // ---- parse_resume_args ----

    #[test]
    fn parses_cwd_before_session_id_and_defaults_terminal_to_iterm2() {
        let parsed = parse_resume_args(&args(&["--cwd", "/tmp/proj", "SESSION-1"])).unwrap();
        assert_eq!(parsed.cwd, PathBuf::from("/tmp/proj"));
        assert_eq!(parsed.session_id, "SESSION-1");
        // §4.4: omitting --terminal defaults to iterm2.
        assert_eq!(parsed.terminal, TerminalKind::Iterm2);
    }

    #[test]
    fn parses_an_explicit_apple_terminal() {
        let parsed =
            parse_resume_args(&args(&["--cwd", "/tmp/proj", "--terminal", "apple-terminal", "S"]))
                .unwrap();
        assert_eq!(parsed.terminal, TerminalKind::AppleTerminal);
    }

    #[test]
    fn parses_an_explicit_iterm2() {
        let parsed =
            parse_resume_args(&args(&["--terminal", "iterm2", "--cwd", "/tmp/proj", "S"])).unwrap();
        assert_eq!(parsed.terminal, TerminalKind::Iterm2);
    }

    #[test]
    fn parses_an_explicit_ghostty() {
        let parsed =
            parse_resume_args(&args(&["--cwd", "/tmp/proj", "--terminal", "ghostty", "S"]))
                .unwrap();
        assert_eq!(parsed.terminal, TerminalKind::Ghostty);
    }

    #[test]
    fn an_unknown_terminal_value_is_an_error() {
        assert!(
            parse_resume_args(&args(&["--cwd", "/tmp/proj", "--terminal", "tmux", "S"])).is_err()
        );
    }

    #[test]
    fn the_unknown_terminal_error_lists_all_three_terminals() {
        let e = parse_resume_args(&args(&["--cwd", "/tmp/proj", "--terminal", "tmux", "S"]))
            .unwrap_err();
        assert!(e.contains("iterm2|apple-terminal|ghostty"), "{e}");
    }

    #[test]
    fn the_usage_text_lists_all_three_terminals() {
        let e = parse_resume_args(&args(&["S"])).unwrap_err();
        assert_eq!(e, USAGE);
        assert!(e.contains("[--terminal iterm2|apple-terminal|ghostty]"), "{e}");
    }

    #[test]
    fn terminal_flag_with_no_value_is_an_error() {
        assert!(parse_resume_args(&args(&["--cwd", "/tmp/proj", "S", "--terminal"])).is_err());
    }

    #[test]
    fn parses_session_id_before_cwd() {
        let parsed = parse_resume_args(&args(&["SESSION-1", "--cwd", "/tmp/proj"])).unwrap();
        assert_eq!(parsed.cwd, PathBuf::from("/tmp/proj"));
        assert_eq!(parsed.session_id, "SESSION-1");
    }

    #[test]
    fn fork_defaults_to_false_when_omitted() {
        let parsed = parse_resume_args(&args(&["--cwd", "/tmp/proj", "S"])).unwrap();
        assert!(!parsed.fork);
    }

    #[test]
    fn parses_fork_after_the_session_id() {
        let parsed = parse_resume_args(&args(&["--cwd", "/tmp/proj", "S", "--fork"])).unwrap();
        assert!(parsed.fork);
        assert_eq!(parsed.session_id, "S");
        assert_eq!(parsed.cwd, PathBuf::from("/tmp/proj"));
    }

    #[test]
    fn parses_fork_first_before_every_other_argument() {
        let parsed = parse_resume_args(&args(&[
            "--fork",
            "--terminal",
            "apple-terminal",
            "--cwd",
            "/tmp/proj",
            "S",
        ]))
        .unwrap();
        assert!(parsed.fork);
        assert_eq!(parsed.terminal, TerminalKind::AppleTerminal);
        assert_eq!(parsed.session_id, "S");
        assert_eq!(parsed.cwd, PathBuf::from("/tmp/proj"));
    }

    #[test]
    fn parses_fork_between_other_options() {
        let parsed = parse_resume_args(&args(&[
            "--cwd",
            "/tmp/proj",
            "--fork",
            "--terminal",
            "iterm2",
            "S",
        ]))
        .unwrap();
        assert!(parsed.fork);
        assert_eq!(parsed.terminal, TerminalKind::Iterm2);
        assert_eq!(parsed.session_id, "S");
    }

    #[test]
    fn fork_does_not_consume_the_following_token() {
        // `--fork` takes no value: the next token is still the session id.
        let parsed = parse_resume_args(&args(&["--fork", "S", "--cwd", "/tmp/proj"])).unwrap();
        assert!(parsed.fork);
        assert_eq!(parsed.session_id, "S");
    }

    #[test]
    fn fork_alone_still_requires_cwd_and_session_id() {
        assert!(parse_resume_args(&args(&["--fork"])).is_err());
        assert!(parse_resume_args(&args(&["--fork", "S"])).is_err());
        assert!(parse_resume_args(&args(&["--fork", "--cwd", "/tmp/proj"])).is_err());
    }

    #[test]
    fn missing_cwd_is_an_error() {
        assert!(parse_resume_args(&args(&["SESSION-1"])).is_err());
    }

    #[test]
    fn missing_session_id_is_an_error() {
        assert!(parse_resume_args(&args(&["--cwd", "/tmp/proj"])).is_err());
    }

    #[test]
    fn cwd_flag_with_no_value_is_an_error() {
        assert!(parse_resume_args(&args(&["--cwd"])).is_err());
    }

    #[test]
    fn a_second_positional_argument_is_an_error() {
        assert!(parse_resume_args(&args(&["--cwd", "/tmp/proj", "SESSION-1", "extra"])).is_err());
    }

    #[test]
    fn no_arguments_is_an_error() {
        assert!(parse_resume_args(&args(&[])).is_err());
    }

    // ---- run_resume: the answer's mapping (§4.4) ----

    #[test]
    fn opened_is_exit_0() {
        let report = resume_report(ResumeResponse {
            ok: true,
            resume: ResumeOutcome::Opened,
            message: None,
        });
        assert_eq!(report.exit_code, exitcode::OK);
        assert_eq!(report.message, None);
    }

    #[test]
    fn permission_denied_is_exit_3() {
        let report = resume_report(ResumeResponse {
            ok: true,
            resume: ResumeOutcome::PermissionDenied,
            message: Some("osascript automation permission for the terminal is denied".to_string()),
        });
        assert_eq!(report.exit_code, exitcode::TCC_DENIED);
        assert_eq!(
            report.message.as_deref(),
            Some("shiibar-cc resume: osascript automation permission for the terminal is denied")
        );
    }

    #[test]
    fn without_a_daemon_it_is_exit_1_with_the_daemon_message() {
        let dir = tempfile::tempdir().unwrap();
        let report = run_resume(
            &dir.path().join("no-such-socket"),
            dir.path(),
            "SESSION-1",
            TerminalKind::Iterm2,
            false,
        );
        assert_eq!(report.exit_code, exitcode::ERROR);
        assert_eq!(report.message.as_deref(), Some(daemon::DAEMON_NOT_RUNNING));
    }
}
