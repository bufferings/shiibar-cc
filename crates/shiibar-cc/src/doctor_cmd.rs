//! `shiibar-cc doctor [--json]` (DESIGN.md §4.4): send the `doctor` request
//! (§4.2) and print its checks — the human form (`[ok]` / `[info]` /
//! `[warn]` / `[fail]` lines) or `--json` (`{"checks":[...]}`). The daemon
//! runs every check; its PATH checks search the daemon's own PATH (§4.4).
//!
//! Without a daemon no check can run, so doctor shows only the daemon check,
//! as a failure whose hint says to open the app, and exits 1.

use crate::daemon::DAEMON_NOT_RUNNING_HINT;
use crate::exitcode;
use serde::Serialize;
use shiibar_cc_client::ClientError;
use shiibar_cc_proto::{CheckStatus, DoctorCheck, DoctorResponse, Request};
use std::path::Path;

pub struct DoctorReport {
    pub lines: Vec<String>,
    pub exit_code: i32,
}

#[derive(Serialize)]
struct DoctorJson<'a> {
    checks: &'a [DoctorCheck],
}

/// `{"checks":[...]}` per DESIGN.md §4.4.
pub fn checks_to_json(checks: &[DoctorCheck]) -> String {
    serde_json::to_string(&DoctorJson { checks }).expect("DoctorCheck serialization is infallible (plain strings/enums)")
}

/// 1 when the daemon check failed ("connection / internal error, including
/// daemon absent", §4.4's common table); every other check is advisory —
/// doctor's job is to show every problem in one pass. `--json` uses the same
/// rule.
pub fn exit_code_for(checks: &[DoctorCheck]) -> i32 {
    let daemon_unreachable = checks
        .iter()
        .any(|c| c.id == "daemon" && c.status == CheckStatus::Fail);
    if daemon_unreachable {
        exitcode::ERROR
    } else {
        exitcode::OK
    }
}

/// The checks: the daemon's answer, or the failed daemon check alone when
/// the request did not get one.
pub fn run_doctor_checks(socket_path: &Path) -> Vec<DoctorCheck> {
    match shiibar_cc_client::connection::request::<DoctorResponse>(socket_path, &Request::Doctor) {
        Ok(resp) => resp.checks,
        Err(e) => vec![unreachable_check(socket_path, e)],
    }
}

fn unreachable_check(socket_path: &Path, error: ClientError) -> DoctorCheck {
    // Only a failed connection means the daemon isn't running; a daemon that
    // answered with an error or garbage gets no hint.
    let hint = matches!(error, ClientError::Connect(_)).then(|| DAEMON_NOT_RUNNING_HINT.to_string());
    DoctorCheck {
        id: "daemon".to_string(),
        status: CheckStatus::Fail,
        summary: format!("daemon not reachable at {}: {error}", socket_path.display()),
        hint,
    }
}

pub fn run_doctor(socket_path: &Path) -> DoctorReport {
    let checks = run_doctor_checks(socket_path);
    DoctorReport {
        lines: checks.iter().map(DoctorCheck::human_line).collect(),
        exit_code: exit_code_for(&checks),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_daemon_only_the_failed_daemon_check_is_shown_with_exit_1() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shiibar-ccd.sock");
        let report = run_doctor(&socket);
        assert_eq!(report.exit_code, exitcode::ERROR);
        assert_eq!(report.lines.len(), 1, "{:?}", report.lines);
        assert!(report.lines[0].starts_with("[fail] daemon not reachable at "), "{}", report.lines[0]);
        assert!(
            report.lines[0].ends_with("(the daemon isn't running; open Shiibar CC first)"),
            "{}",
            report.lines[0]
        );

        let checks = run_doctor_checks(&socket);
        assert_eq!(exit_code_for(&checks), report.exit_code, "--json uses the same exit code");
        let value: serde_json::Value = serde_json::from_str(&checks_to_json(&checks)).unwrap();
        let array = value["checks"].as_array().unwrap();
        assert_eq!(array.len(), 1);
        assert_eq!(array[0]["id"], "daemon");
        assert_eq!(array[0]["status"], "fail");
        assert_eq!(array[0]["hint"], "the daemon isn't running; open Shiibar CC first");
    }

    #[test]
    fn a_reachable_daemon_is_exit_0_whatever_the_other_checks_say() {
        let checks = vec![
            DoctorCheck {
                id: "daemon".to_string(),
                status: CheckStatus::Ok,
                summary: "daemon reachable".to_string(),
                hint: None,
            },
            DoctorCheck {
                id: "hook_path".to_string(),
                status: CheckStatus::Fail,
                summary: "shiibar-cc-hook is not on PATH".to_string(),
                hint: None,
            },
        ];
        assert_eq!(exit_code_for(&checks), exitcode::OK);
    }

    #[test]
    fn info_is_its_own_json_value_and_human_tag() {
        let check = DoctorCheck {
            id: "tcc_iterm2".to_string(),
            status: CheckStatus::Info,
            summary: "iTerm2 is not running; Automation permission not checked".to_string(),
            hint: None,
        };
        assert!(checks_to_json(std::slice::from_ref(&check)).contains(r#""status":"info""#));
        assert_eq!(
            check.human_line(),
            "[info] iTerm2 is not running; Automation permission not checked"
        );
    }
}
