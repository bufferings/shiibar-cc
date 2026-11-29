//! The terminal operation requests (DESIGN.md §4.2): `focus`, `focused` and
//! `open_resume_window`, as outcomes of the terminal modules' results. The
//! server runs each on a worker thread (`worker::run`) and, for a
//! successful `focus`, applies `seen` on the serial flow before it answers.
//!
//! `Err` is a terminal execution error, sent as `{"ok":false,"error":...}`;
//! an Automation (TCC) denial is an `Ok` outcome, so a client can raise its
//! permission warning from the value (§4.5 "making failures visible").

use crate::terminal::{self, AppleScriptRunner, TerminalError, TerminalKind, is_process_target};
use shiibar_cc_proto::{FocusOutcome, ResumeOutcome};
use std::path::Path;

/// `message` of a `not_jumpable` focus: the session runs in a terminal
/// Shiibar CC can't drive, so there is no tab to jump to.
pub const NOT_JUMPABLE_MESSAGE: &str =
    "the session is running in a terminal Shiibar CC can't drive; there is no tab to jump to";

/// `message` of a `permission_denied` focus or `open_resume_window`.
pub const PERMISSION_DENIED_MESSAGE: &str = "osascript automation permission for the terminal is denied";

/// The `message` that goes with a focus outcome (§4.2): text only for
/// `not_jumpable` and `permission_denied`.
pub fn focus_message(outcome: FocusOutcome) -> Option<String> {
    match outcome {
        FocusOutcome::NotJumpable => Some(NOT_JUMPABLE_MESSAGE.to_string()),
        FocusOutcome::PermissionDenied => Some(PERMISSION_DENIED_MESSAGE.to_string()),
        FocusOutcome::Focused | FocusOutcome::NotFound | FocusOutcome::Unknown => None,
    }
}

/// `focus` (§4.2, §4.3): a `process:` target is `not_jumpable` without
/// running osascript; an unknown prefix or an empty target is `not_found`
/// (the dispatch routes it to no module).
pub fn focus_target(target: &str, runner: &dyn AppleScriptRunner) -> Result<FocusOutcome, String> {
    if is_process_target(target) {
        return Ok(FocusOutcome::NotJumpable);
    }
    match terminal::focus(target, runner) {
        Ok(()) => Ok(FocusOutcome::Focused),
        Err(TerminalError::NoMatch) => Ok(FocusOutcome::NotFound),
        Err(TerminalError::PermissionDenied) => Ok(FocusOutcome::PermissionDenied),
        Err(TerminalError::Other(msg)) => Err(msg),
    }
}

/// The result of `focused` (§4.2): the frontmost supported terminal's
/// session target, or a TCC denial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Focused {
    pub target: Option<String>,
    pub permission_denied: bool,
}

/// `focused` (§4.2, §4.3).
pub fn focused_target(runner: &dyn AppleScriptRunner) -> Result<Focused, String> {
    match terminal::focused(runner) {
        Ok(target) => Ok(Focused {
            target,
            permission_denied: false,
        }),
        Err(TerminalError::PermissionDenied) => Ok(Focused {
            target: None,
            permission_denied: true,
        }),
        Err(e) => Err(e.to_string()),
    }
}

/// `open_resume_window` (§4.2, §4.6): validate `cwd` (absolute and an
/// existing directory — before any AppleScript, since a transcript can
/// outlive the folder it was recorded in), then open a new window in
/// `terminal` there running `claude --resume <session_id>`, with
/// `--fork-session` appended when `fork` is true. The error texts name the
/// CLI's `--cwd` option, the field this value comes from in `shiibar-cc
/// resume`.
pub fn open_resume_window(
    cwd: &str,
    session_id: &str,
    terminal: TerminalKind,
    fork: bool,
    runner: &dyn AppleScriptRunner,
) -> Result<ResumeOutcome, String> {
    let path = Path::new(cwd);
    if !path.is_absolute() {
        return Err(format!("--cwd must be an absolute path, got '{cwd}'"));
    }
    if !path.is_dir() {
        return Err(format!("--cwd does not exist: '{cwd}'"));
    }
    match terminal::open_resume_window(terminal, cwd, session_id, fork, runner) {
        Ok(()) => Ok(ResumeOutcome::Opened),
        Err(TerminalError::PermissionDenied) => Ok(ResumeOutcome::PermissionDenied),
        // `open_resume_window` always creates a new window and never
        // searches for one, so no-match is not a real outcome; it is an
        // internal error rather than a silent success.
        Err(TerminalError::NoMatch) => Err("unexpected internal error (no-match result)".to_string()),
        Err(TerminalError::Other(msg)) => Err(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::AppleScriptOutput;
    use std::sync::Mutex;

    fn out(success: bool, stdout: &str, stderr: &str) -> AppleScriptOutput {
        AppleScriptOutput {
            success,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
        }
    }

    /// Returns pre-scripted outputs in order (one per call).
    struct ScriptedRunner {
        outputs: Mutex<Vec<AppleScriptOutput>>,
    }

    impl ScriptedRunner {
        fn new(outputs: Vec<AppleScriptOutput>) -> Self {
            Self {
                outputs: Mutex::new(outputs),
            }
        }
    }

    impl AppleScriptRunner for ScriptedRunner {
        fn run(&self, _script: &str) -> std::io::Result<AppleScriptOutput> {
            let mut outputs = self.outputs.lock().unwrap();
            assert!(!outputs.is_empty(), "ScriptedRunner ran out of canned outputs");
            Ok(outputs.remove(0))
        }
    }

    /// Answers every script with the same output.
    struct SameRunner {
        output: AppleScriptOutput,
    }

    impl AppleScriptRunner for SameRunner {
        fn run(&self, _script: &str) -> std::io::Result<AppleScriptOutput> {
            Ok(self.output.clone())
        }
    }

    struct PanicRunner;
    impl AppleScriptRunner for PanicRunner {
        fn run(&self, _script: &str) -> std::io::Result<AppleScriptOutput> {
            panic!("osascript must not run here");
        }
    }

    /// The iterm2 module's answer to its preliminary running query, sent
    /// before every iTerm2 script other than resume.
    fn iterm2_running() -> AppleScriptOutput {
        out(true, "RUNNING\n", "")
    }

    // ---- focus (§4.2) ----

    #[test]
    fn focus_no_matching_session_is_not_found() {
        let runner = ScriptedRunner::new(vec![iterm2_running(), out(true, "NOTFOUND\n", "")]);
        assert_eq!(focus_target("w0t0p0:UUID", &runner), Ok(FocusOutcome::NotFound));
    }

    #[test]
    fn focus_when_iterm2_is_not_running_is_not_found_after_only_the_running_query() {
        let runner = ScriptedRunner::new(vec![out(true, "NOT_RUNNING\n", "")]);
        assert_eq!(focus_target("w0t0p0:UUID", &runner), Ok(FocusOutcome::NotFound));
        assert!(runner.outputs.lock().unwrap().is_empty());
    }

    #[test]
    fn focus_tcc_denied_is_permission_denied_with_its_message() {
        let runner = ScriptedRunner::new(vec![
            iterm2_running(),
            out(false, "", "Not authorized to send Apple events to iTerm2. (-1743)"),
        ]);
        let outcome = focus_target("w0t0p0:UUID", &runner).unwrap();
        assert_eq!(outcome, FocusOutcome::PermissionDenied);
        assert_eq!(focus_message(outcome).as_deref(), Some(PERMISSION_DENIED_MESSAGE));
    }

    #[test]
    fn successful_focus_is_focused_without_a_message() {
        let runner = ScriptedRunner::new(vec![iterm2_running(), out(true, "FOUND\n", "")]);
        let outcome = focus_target("w0t0p0:DEST-UUID", &runner).unwrap();
        assert_eq!(outcome, FocusOutcome::Focused);
        assert_eq!(focus_message(outcome), None);
    }

    #[test]
    fn focus_other_osascript_error_is_an_error() {
        let runner = ScriptedRunner::new(vec![iterm2_running(), out(false, "", "some other osascript error")]);
        assert!(focus_target("iterm2:UUID", &runner).is_err());
    }

    #[test]
    fn focus_of_a_process_target_is_not_jumpable_without_osascript() {
        let outcome = focus_target("process:48213", &PanicRunner).unwrap();
        assert_eq!(outcome, FocusOutcome::NotJumpable);
        assert_eq!(focus_message(outcome).as_deref(), Some(NOT_JUMPABLE_MESSAGE));
    }

    #[test]
    fn focus_of_an_unknown_prefix_or_an_empty_target_is_not_found_without_osascript() {
        assert_eq!(focus_target("tmux:%3", &PanicRunner), Ok(FocusOutcome::NotFound));
        assert_eq!(focus_target("", &PanicRunner), Ok(FocusOutcome::NotFound));
    }

    #[test]
    fn not_found_has_no_message() {
        assert_eq!(focus_message(FocusOutcome::NotFound), None);
    }

    // ---- focused (§4.2) ----

    #[test]
    fn focused_with_a_frontmost_iterm2_session_is_its_prefixed_target() {
        let runner = ScriptedRunner::new(vec![iterm2_running(), out(true, "FOCUSED:UUID-1\n", "")]);
        assert_eq!(
            focused_target(&runner),
            Ok(Focused {
                target: Some("iterm2:UUID-1".to_string()),
                permission_denied: false
            })
        );
    }

    #[test]
    fn focused_with_no_supported_terminal_frontmost_is_no_target() {
        // iTerm2 running, the iTerm2 and Terminal.app `focused` scripts
        // answer NONE, Ghostty's version query answers not running.
        let runner = ScriptedRunner::new(vec![
            iterm2_running(),
            out(true, "NONE\n", ""),
            out(true, "NONE\n", ""),
            out(true, "NOT_RUNNING\n", ""),
        ]);
        assert_eq!(
            focused_target(&runner),
            Ok(Focused {
                target: None,
                permission_denied: false
            })
        );
    }

    #[test]
    fn focused_with_tcc_denied_is_permission_denied() {
        let runner = ScriptedRunner::new(vec![
            iterm2_running(),
            out(false, "", "Not authorized to send Apple events to System Events. (-1743)"),
        ]);
        assert_eq!(
            focused_target(&runner),
            Ok(Focused {
                target: None,
                permission_denied: true
            })
        );
    }

    #[test]
    fn focused_with_other_osascript_error_is_an_error() {
        let runner = ScriptedRunner::new(vec![iterm2_running(), out(false, "", "some other osascript error")]);
        assert!(focused_target(&runner).is_err());
    }

    // ---- open_resume_window: cwd validation happens before any AppleScript ----

    #[test]
    fn relative_cwd_is_an_error_and_never_touches_osascript() {
        let result = open_resume_window("relative/path", "SESSION-1", TerminalKind::Iterm2, false, &PanicRunner);
        assert_eq!(result, Err("--cwd must be an absolute path, got 'relative/path'".to_string()));
    }

    #[test]
    fn nonexistent_cwd_is_an_error_and_never_touches_osascript() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let missing = missing.to_str().unwrap();
        let result = open_resume_window(missing, "SESSION-1", TerminalKind::Iterm2, false, &PanicRunner);
        assert_eq!(result, Err(format!("--cwd does not exist: '{missing}'")));
    }

    // ---- open_resume_window: outcome mapping ----

    fn temp_cwd() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_string();
        (dir, path)
    }

    #[test]
    fn successful_resume_is_opened() {
        let (_dir, cwd) = temp_cwd();
        let runner = SameRunner {
            output: out(true, "OK\n", ""),
        };
        assert_eq!(
            open_resume_window(&cwd, "SESSION-1", TerminalKind::Iterm2, false, &runner),
            Ok(ResumeOutcome::Opened)
        );
    }

    #[test]
    fn resume_tcc_denied_is_permission_denied() {
        let (_dir, cwd) = temp_cwd();
        let runner = SameRunner {
            output: out(false, "", "Not authorized to send Apple events to iTerm2. (-1743)"),
        };
        assert_eq!(
            open_resume_window(&cwd, "SESSION-1", TerminalKind::Iterm2, false, &runner),
            Ok(ResumeOutcome::PermissionDenied)
        );
    }

    /// Records the script it was asked to run, so a test can check the
    /// command line that would be typed into the new window.
    struct CapturingRunner {
        scripts: std::cell::RefCell<Vec<String>>,
    }

    impl CapturingRunner {
        fn new() -> Self {
            CapturingRunner {
                scripts: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl AppleScriptRunner for CapturingRunner {
        fn run(&self, script: &str) -> std::io::Result<AppleScriptOutput> {
            self.scripts.borrow_mut().push(script.to_string());
            Ok(out(true, "OK\n", ""))
        }
    }

    #[test]
    fn fork_appends_fork_session_in_both_terminals() {
        for terminal in [TerminalKind::Iterm2, TerminalKind::AppleTerminal] {
            let (_dir, cwd) = temp_cwd();
            let runner = CapturingRunner::new();
            assert_eq!(
                open_resume_window(&cwd, "SESSION-1", terminal, true, &runner),
                Ok(ResumeOutcome::Opened)
            );
            let scripts = runner.scripts.borrow();
            assert_eq!(scripts.len(), 1);
            assert!(
                scripts[0].contains("claude --resume 'SESSION-1' --fork-session\""),
                "{terminal:?}: {}",
                scripts[0]
            );
        }
    }

    #[test]
    fn no_fork_omits_fork_session_in_both_terminals() {
        for terminal in [TerminalKind::Iterm2, TerminalKind::AppleTerminal] {
            let (_dir, cwd) = temp_cwd();
            let runner = CapturingRunner::new();
            assert_eq!(
                open_resume_window(&cwd, "SESSION-1", terminal, false, &runner),
                Ok(ResumeOutcome::Opened)
            );
            let scripts = runner.scripts.borrow();
            assert_eq!(scripts.len(), 1);
            assert!(scripts[0].contains("claude --resume 'SESSION-1'\""));
            assert!(!scripts[0].contains("--fork-session"));
        }
    }

    #[test]
    fn fork_with_a_relative_cwd_is_still_an_error_without_osascript() {
        // `fork` changes nothing about the cwd check.
        let runner = CapturingRunner::new();
        assert!(open_resume_window("relative/path", "SESSION-1", TerminalKind::Iterm2, true, &runner).is_err());
        assert!(runner.scripts.borrow().is_empty());
    }

    #[test]
    fn fork_tcc_denied_is_still_permission_denied() {
        let (_dir, cwd) = temp_cwd();
        let runner = SameRunner {
            output: out(false, "", "Not authorized to send Apple events to Terminal. (-1743)"),
        };
        assert_eq!(
            open_resume_window(&cwd, "SESSION-1", TerminalKind::AppleTerminal, true, &runner),
            Ok(ResumeOutcome::PermissionDenied)
        );
    }

    // ---- open_resume_window in Ghostty (§4.3) ----

    /// Answers the ghostty module's version query with `version_stdout` and
    /// any other script with `OK`, recording every script.
    struct GhosttyRunner {
        version_stdout: &'static str,
        scripts: std::cell::RefCell<Vec<String>>,
    }

    impl GhosttyRunner {
        fn new(version_stdout: &'static str) -> Self {
            GhosttyRunner {
                version_stdout,
                scripts: std::cell::RefCell::new(Vec::new()),
            }
        }
    }

    impl AppleScriptRunner for GhosttyRunner {
        fn run(&self, script: &str) -> std::io::Result<AppleScriptOutput> {
            self.scripts.borrow_mut().push(script.to_string());
            if script.contains(r#"return "VERSION:""#) {
                Ok(out(true, self.version_stdout, ""))
            } else {
                Ok(out(true, "OK\n", ""))
            }
        }
    }

    #[test]
    fn ghostty_resume_opens_a_window() {
        for (version_stdout, fork) in [
            ("VERSION:1.4.0\n", false),
            ("VERSION:1.4.0\n", true),
            // Not running: the resume script itself launches Ghostty.
            ("NOT_RUNNING\n", false),
        ] {
            let (_dir, cwd) = temp_cwd();
            let runner = GhosttyRunner::new(version_stdout);
            assert_eq!(
                open_resume_window(&cwd, "SESSION-1", TerminalKind::Ghostty, fork, &runner),
                Ok(ResumeOutcome::Opened),
                "{version_stdout:?}"
            );
            let scripts = runner.scripts.borrow();
            assert_eq!(scripts.len(), 2, "version query, then the resume script");
            assert!(scripts[1].contains("initial input"));
            let expected_tail = if fork {
                "claude --resume 'SESSION-1' --fork-session\""
            } else {
                "claude --resume 'SESSION-1'\""
            };
            assert!(scripts[1].contains(expected_tail), "{}", scripts[1]);
        }
    }

    #[test]
    fn ghostty_older_than_the_minimum_version_is_an_error_with_the_update_message() {
        for fork in [false, true] {
            let (_dir, cwd) = temp_cwd();
            let runner = GhosttyRunner::new("VERSION:1.3.1\n");
            assert_eq!(
                open_resume_window(&cwd, "SESSION-1", TerminalKind::Ghostty, fork, &runner),
                Err(crate::ghostty::UNSUPPORTED_VERSION_MESSAGE.to_string())
            );
            assert_eq!(runner.scripts.borrow().len(), 1, "no window is opened for an old Ghostty");
        }
    }

    #[test]
    fn ghostty_tcc_denied_is_permission_denied() {
        let (_dir, cwd) = temp_cwd();
        let runner = SameRunner {
            output: out(false, "", "Not authorized to send Apple events to Ghostty. (-1743)"),
        };
        assert_eq!(
            open_resume_window(&cwd, "SESSION-1", TerminalKind::Ghostty, false, &runner),
            Ok(ResumeOutcome::PermissionDenied)
        );
    }

    #[test]
    fn ghostty_with_a_relative_cwd_is_an_error_without_osascript() {
        let runner = GhosttyRunner::new("VERSION:1.4.0\n");
        assert!(open_resume_window("relative/path", "SESSION-1", TerminalKind::Ghostty, false, &runner).is_err());
        assert!(runner.scripts.borrow().is_empty());
    }

    #[test]
    fn other_osascript_failure_is_an_error() {
        let (_dir, cwd) = temp_cwd();
        let runner = SameRunner {
            output: out(false, "", "some other osascript error"),
        };
        assert!(open_resume_window(&cwd, "SESSION-1", TerminalKind::Iterm2, false, &runner).is_err());
    }
}
