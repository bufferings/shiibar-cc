//! `shiibar-cc focus <selector>` / `focused` (DESIGN.md §4.4): send the
//! `focus` / `focused` request (§4.2) and turn the answer into the exit code
//! and stderr. The daemon runs the terminal operation and, for a successful
//! focus, applies `seen` itself.

use crate::daemon::{self, Failure};
use crate::exitcode;
use shiibar_cc_client::selector::{SelectError, Selector, resolve_selector};
use shiibar_cc_proto::{FocusOutcome, FocusResponse, FocusedResponse, ListResponse, Request};
use std::path::{Path, PathBuf};

/// stderr for a `process:` target (§4.4): the session runs in a terminal
/// shiibar can't drive, so there is no tab to jump to. Kept distinct from
/// `NO_MATCHING_SESSION_MESSAGE` (a tab that is gone) so a caller can tell
/// the two exit-2 cases apart.
pub const PROCESS_TARGET_MESSAGE: &str =
    "shiibar-cc focus: the session is running in a terminal Shiibar CC can't drive; there is no tab to jump to";

/// stderr when the terminal scan finds no session for the target (§4.4).
pub const NO_MATCHING_SESSION_MESSAGE: &str =
    "shiibar-cc focus: no matching terminal session (tab may be closed)";

/// stderr for a denied Automation (TCC) permission when the daemon's answer
/// carries no text.
const PERMISSION_DENIED_MESSAGE: &str = "osascript automation permission for the terminal is denied";

pub struct FocusReport {
    pub exit_code: i32,
    pub message: Option<String>,
}

impl From<Failure> for FocusReport {
    fn from(f: Failure) -> Self {
        FocusReport {
            exit_code: f.exit_code,
            message: Some(f.message),
        }
    }
}

fn err(code: i32, msg: impl Into<String>) -> FocusReport {
    FocusReport {
        exit_code: code,
        message: Some(msg.into()),
    }
}

/// `focus <selector>` (§4.4 "focus's selector resolution"): an exact-match
/// target is the destination itself; `.` (cwd match) is resolved with
/// `list` first, since "which agent's cwd matches mine" isn't answerable
/// from the selector alone.
pub fn run_focus(socket_path: &Path, selector_arg: &str, cwd: PathBuf) -> FocusReport {
    let selector = Selector::parse(selector_arg, cwd);

    let dest_target = match selector {
        Selector::Target(t) => t,
        Selector::Cwd(_) => {
            let agents = match daemon::request::<ListResponse>(socket_path, &Request::List, "shiibar-cc focus") {
                Ok(resp) => resp.agents,
                Err(f) => return f.into(),
            };
            match resolve_selector(&selector, &agents) {
                Ok(agent) => agent.target.clone(),
                Err(SelectError::NoMatch) => {
                    return err(exitcode::NOT_FOUND, "shiibar-cc focus: no agent matches the given selector");
                }
                Err(SelectError::Ambiguous(n)) => {
                    return err(
                        exitcode::ERROR,
                        format!("shiibar-cc focus: selector matches {n} agents; use an exact target"),
                    );
                }
            }
        }
    };

    let req = Request::Focus { target: dest_target };
    match daemon::request::<FocusResponse>(socket_path, &req, "shiibar-cc focus") {
        Ok(resp) => focus_report(resp),
        Err(f) => f.into(),
    }
}

/// The exit code and stderr of a `focus` answer (§4.4): focused 0;
/// not_found and not_jumpable 2, each with its own message; a TCC denial 3.
fn focus_report(resp: FocusResponse) -> FocusReport {
    match resp.focus {
        FocusOutcome::Focused => FocusReport {
            exit_code: exitcode::OK,
            message: None,
        },
        FocusOutcome::NotFound => err(exitcode::NOT_FOUND, NO_MATCHING_SESSION_MESSAGE),
        FocusOutcome::NotJumpable => match resp.message {
            Some(m) => err(exitcode::NOT_FOUND, format!("shiibar-cc focus: {m}")),
            None => err(exitcode::NOT_FOUND, PROCESS_TARGET_MESSAGE),
        },
        FocusOutcome::PermissionDenied => err(
            exitcode::TCC_DENIED,
            format!(
                "shiibar-cc focus: {}",
                resp.message.as_deref().unwrap_or(PERMISSION_DENIED_MESSAGE)
            ),
        ),
        FocusOutcome::Unknown => err(exitcode::ERROR, "shiibar-cc focus: unexpected answer from shiibar-ccd"),
    }
}

/// `focused` (§4.4): the frontmost supported terminal's session target.
pub struct FocusedReport {
    pub exit_code: i32,
    pub target: Option<String>,
    pub message: Option<String>,
}

pub fn run_focused(socket_path: &Path) -> FocusedReport {
    match daemon::request::<FocusedResponse>(socket_path, &Request::Focused, "shiibar-cc focused") {
        Ok(resp) => focused_report(resp),
        Err(f) => FocusedReport {
            exit_code: f.exit_code,
            target: None,
            message: Some(f.message),
        },
    }
}

/// A target is 0; no supported terminal frontmost is 2; a TCC denial is 3.
fn focused_report(resp: FocusedResponse) -> FocusedReport {
    if resp.permission_denied {
        return FocusedReport {
            exit_code: exitcode::TCC_DENIED,
            target: None,
            message: Some(format!("shiibar-cc focused: {PERMISSION_DENIED_MESSAGE}")),
        };
    }
    match resp.target {
        Some(target) => FocusedReport {
            exit_code: exitcode::OK,
            target: Some(target),
            message: None,
        },
        None => FocusedReport {
            exit_code: exitcode::NOT_FOUND,
            target: None,
            message: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus(outcome: FocusOutcome, message: Option<&str>) -> FocusReport {
        focus_report(FocusResponse {
            ok: true,
            focus: outcome,
            message: message.map(str::to_string),
        })
    }

    #[test]
    fn focused_outcome_is_exit_0_without_a_message() {
        let report = focus(FocusOutcome::Focused, None);
        assert_eq!(report.exit_code, exitcode::OK);
        assert_eq!(report.message, None);
    }

    #[test]
    fn not_found_is_exit_2_with_the_closed_tab_message() {
        let report = focus(FocusOutcome::NotFound, None);
        assert_eq!(report.exit_code, exitcode::NOT_FOUND);
        assert_eq!(report.message.as_deref(), Some(NO_MATCHING_SESSION_MESSAGE));
    }

    #[test]
    fn not_jumpable_is_exit_2_with_the_process_target_message() {
        let report = focus(
            FocusOutcome::NotJumpable,
            Some("the session is running in a terminal Shiibar CC can't drive; there is no tab to jump to"),
        );
        assert_eq!(report.exit_code, exitcode::NOT_FOUND);
        assert_eq!(report.message.as_deref(), Some(PROCESS_TARGET_MESSAGE));
        assert_ne!(PROCESS_TARGET_MESSAGE, NO_MATCHING_SESSION_MESSAGE);
    }

    #[test]
    fn permission_denied_is_exit_3() {
        let report = focus(FocusOutcome::PermissionDenied, Some(PERMISSION_DENIED_MESSAGE));
        assert_eq!(report.exit_code, exitcode::TCC_DENIED);
        assert_eq!(
            report.message.as_deref(),
            Some("shiibar-cc focus: osascript automation permission for the terminal is denied")
        );
    }

    #[test]
    fn focus_without_a_daemon_is_exit_1_with_the_daemon_message() {
        let dir = tempfile::tempdir().unwrap();
        let report = run_focus(&dir.path().join("no-such-socket"), "w0t0p0:UUID", dir.path().to_path_buf());
        assert_eq!(report.exit_code, exitcode::ERROR);
        assert_eq!(report.message.as_deref(), Some(daemon::DAEMON_NOT_RUNNING));
    }

    #[test]
    fn focus_with_a_dot_selector_and_no_daemon_is_exit_1() {
        let dir = tempfile::tempdir().unwrap();
        let report = run_focus(&dir.path().join("no-such-socket"), ".", dir.path().to_path_buf());
        assert_eq!(report.exit_code, exitcode::ERROR);
    }

    #[test]
    fn focused_maps_target_none_and_permission_denied() {
        let with_target = focused_report(FocusedResponse {
            ok: true,
            target: Some("iterm2:UUID-1".to_string()),
            permission_denied: false,
        });
        assert_eq!(with_target.exit_code, exitcode::OK);
        assert_eq!(with_target.target.as_deref(), Some("iterm2:UUID-1"));
        assert_eq!(with_target.message, None);

        let none = focused_report(FocusedResponse {
            ok: true,
            target: None,
            permission_denied: false,
        });
        assert_eq!(none.exit_code, exitcode::NOT_FOUND);
        assert_eq!(none.target, None);

        let denied = focused_report(FocusedResponse {
            ok: true,
            target: None,
            permission_denied: true,
        });
        assert_eq!(denied.exit_code, exitcode::TCC_DENIED);
        assert!(denied.message.is_some());
    }

    #[test]
    fn focused_without_a_daemon_is_exit_1() {
        let dir = tempfile::tempdir().unwrap();
        let report = run_focused(&dir.path().join("no-such-socket"));
        assert_eq!(report.exit_code, exitcode::ERROR);
        assert_eq!(report.message.as_deref(), Some(daemon::DAEMON_NOT_RUNNING));
    }
}
