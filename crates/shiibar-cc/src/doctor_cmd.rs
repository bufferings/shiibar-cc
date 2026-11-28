//! `shiibar-cc doctor` (DESIGN.md §4.4): checks socket connectivity / hooks
//! configuration / PATH (shiibar-cc-hook and shiibar-cc) / osascript TCC permission / the Space-switch-on-
//! activate system setting, and reports on all of them (rather than
//! stopping at the first failure — the whole point is "which of these is
//! broken?"). Every check target (socket path, the `settings.json` path,
//! the `PATH` search list, the AppleScript runner, the Space-setting
//! reader) is an explicit parameter so this is fully unit-testable without
//! touching the real environment.
//!
//! Each check produces a [`CheckRecord`]; the human-readable text form and
//! `--json` (`{"checks":[...]}`, DESIGN.md §4.4 — read by the app's Setup
//! Check window, §4.5) are both derived from the same records, so the two
//! outputs can never drift from each other's judgement of ok/warn/fail.

use crate::exitcode;
use serde::{Serialize, Serializer};
use shiibar_cc_client::terminal::{AppleScriptRunner, ProbeOutcome, TerminalError};
use shiibar_cc_client::{apple_terminal, ghostty, iterm2};
use shiibar_cc_proto::{InfoResponse, Request};
use std::ffi::OsStr;
use std::path::Path;

pub struct DoctorReport {
    pub lines: Vec<String>,
    pub exit_code: i32,
}

/// ok / warn / fail per DESIGN.md §4.4's JSON schema. `Info` is an extra
/// internal state for the lines that aren't a problem at all (a terminal
/// isn't running, so its TCC probe wasn't attempted) — the human text shows
/// a distinct `[info]` tag, but since the spec's JSON schema only has three
/// values it serializes the same as `Ok`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Ok,
    Info,
    Warn,
    Fail,
}

impl CheckStatus {
    fn human_tag(self) -> &'static str {
        match self {
            CheckStatus::Ok => "[ok]  ",
            CheckStatus::Info => "[info]",
            CheckStatus::Warn => "[warn]",
            CheckStatus::Fail => "[fail]",
        }
    }

    fn json_str(self) -> &'static str {
        match self {
            CheckStatus::Ok | CheckStatus::Info => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
        }
    }
}

impl Serialize for CheckStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.json_str())
    }
}

/// One check's result. `hint` is a short actionable pointer split out of
/// the summary where the existing human text already embedded one
/// parenthetically (e.g. "start it with `shiibar-ccd --foreground`");
/// checks with nothing actionable to add (an `ok`, or an error with no
/// known fix) leave it `None`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CheckRecord {
    pub id: &'static str,
    pub status: CheckStatus,
    pub summary: String,
    pub hint: Option<String>,
}

impl CheckRecord {
    fn new(id: &'static str, status: CheckStatus, summary: String, hint: Option<&str>) -> Self {
        CheckRecord {
            id,
            status,
            summary,
            hint: hint.map(str::to_string),
        }
    }

    /// Reconstructs the original single-line human text: `[tag] summary
    /// (hint)`, or `[tag] summary` when there's no hint.
    fn line(&self) -> String {
        match &self.hint {
            Some(h) => format!("{} {} ({h})", self.status.human_tag(), self.summary),
            None => format!("{} {}", self.status.human_tag(), self.summary),
        }
    }
}

#[derive(Serialize)]
struct DoctorJson<'a> {
    checks: &'a [CheckRecord],
}

/// `{"checks":[...]}` per DESIGN.md §4.4.
pub fn checks_to_json(checks: &[CheckRecord]) -> String {
    serde_json::to_string(&DoctorJson { checks })
        .expect("CheckRecord serialization is infallible (plain strings/enums)")
}

/// Exit-code semantics are unchanged from before this was split into
/// records (DESIGN.md §4.4's common table: 1 = "connection / internal
/// error, including daemon absent"). Every other check is advisory: doctor's
/// job is to show every problem in one pass, not to gate on all of them.
/// `--json` uses the same rule (§4.4: "exit codes mean the same as in the human-facing output").
pub fn exit_code_for(checks: &[CheckRecord]) -> i32 {
    let daemon_unreachable = checks
        .iter()
        .any(|c| c.id == "daemon" && c.status == CheckStatus::Fail);
    if daemon_unreachable {
        exitcode::ERROR
    } else {
        exitcode::OK
    }
}

/// Reads the Space-switch-on-activate system setting. Injected (same shape
/// as [`AppleScriptRunner`]) so the unit tests don't shell out to the real
/// `defaults` command or depend on the developer's actual setting.
///
/// `None` covers every way the read can come back unusable: `defaults`
/// isn't on PATH, it exits non-zero (key never set), or its stdout is
/// empty. DESIGN.md §4.4/§7-1 treat all of those the same as an explicit
/// `1` — the default is on, so doctor prefers a miss over a false alarm —
/// so the trait doesn't need to distinguish them any further than `None`.
pub trait SpacesSettingReader {
    fn read(&self) -> Option<String>;
}

/// Real reader: `defaults read -g AppleSpacesSwitchOnActivate` (DESIGN.md
/// §7-1, confirmed on real hardware: explicit off reads `0`, explicit on
/// reads `1`, and a never-touched machine has no key at all — non-zero
/// exit).
pub struct Defaults;

impl SpacesSettingReader for Defaults {
    fn read(&self) -> Option<String> {
        let output = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleSpacesSwitchOnActivate"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let trimmed = stdout.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}

/// One terminal's TCC-probe outcome as a `CheckRecord` (§4.4). `id` is the
/// per-terminal check id; `name` is the human terminal name. NotRunning is
/// `[info]` (skipped, not a problem — §8.47); denial and other errors are
/// `warn`; granted is `ok`.
fn tcc_check(
    id: &'static str,
    name: &str,
    outcome: Result<ProbeOutcome, TerminalError>,
) -> CheckRecord {
    match outcome {
        Ok(ProbeOutcome::Granted) => CheckRecord::new(
            id,
            CheckStatus::Ok,
            format!("osascript can control {name} (Automation permission granted)"),
            None,
        ),
        Ok(ProbeOutcome::NotRunning) => CheckRecord::new(
            id,
            CheckStatus::Info,
            format!("{name} is not running; Automation permission not checked"),
            None,
        ),
        Err(TerminalError::PermissionDenied) => CheckRecord::new(
            id,
            CheckStatus::Warn,
            format!("osascript Automation permission for {name} is denied"),
            Some("System Settings > Privacy & Security > Automation"),
        ),
        Err(e) => CheckRecord::new(
            id,
            CheckStatus::Warn,
            format!("could not probe {name}: {e}"),
            None,
        ),
    }
}

pub fn run_doctor_checks(
    socket_path: &Path,
    settings_path: &Path,
    path_env: Option<&OsStr>,
    runner: &dyn AppleScriptRunner,
    spaces_reader: &dyn SpacesSettingReader,
) -> Vec<CheckRecord> {
    let mut checks = Vec::new();

    match shiibar_cc_client::connection::request::<InfoResponse>(socket_path, &Request::Info) {
        Ok(info) => {
            checks.push(CheckRecord::new(
                "daemon",
                CheckStatus::Ok,
                format!(
                    "daemon reachable at {} (version {}, started_at {})",
                    socket_path.display(),
                    info.version,
                    info.started_at
                ),
                None,
            ));
            match info.last_report_at {
                Some(ts) => checks.push(CheckRecord::new(
                    "last_report",
                    CheckStatus::Ok,
                    format!("last report received at {ts}"),
                    None,
                )),
                None => checks.push(CheckRecord::new(
                    "last_report",
                    CheckStatus::Warn,
                    "daemon is up but has not received any report yet".to_string(),
                    None,
                )),
            }
        }
        Err(e) => {
            checks.push(CheckRecord::new(
                "daemon",
                CheckStatus::Fail,
                format!(
                    "daemon not reachable at {}: {e}",
                    socket_path.display()
                ),
                Some("start it with `shiibar-ccd --foreground`"),
            ));
        }
    }

    match hooks_plugin_enabled(settings_path) {
        Ok(true) => checks.push(CheckRecord::new(
            "hooks",
            CheckStatus::Ok,
            format!(
                "{HOOKS_PLUGIN_KEY} is enabled in {}",
                settings_path.display()
            ),
            None,
        )),
        Ok(false) => checks.push(CheckRecord::new(
            "hooks",
            CheckStatus::Warn,
            format!(
                "{HOOKS_PLUGIN_KEY} is not enabled in {}",
                settings_path.display()
            ),
            Some(
                "run `/plugin marketplace add bufferings/shiibar-cc` then \
                 `/plugin install shiibar-cc@shiibar-cc`",
            ),
        )),
        Err(e) => checks.push(CheckRecord::new(
            "hooks",
            CheckStatus::Warn,
            format!("could not read {}: {e}", settings_path.display()),
            None,
        )),
    }

    // The hook runs `shiibar-cc-hook`, so without it no hook reaches the
    // daemon (fail). `shiibar-cc` is only for people and scripts; the hook
    // does not use it (warn).
    if executable_on_path(path_env, HOOK_EXECUTABLE).is_some() {
        checks.push(CheckRecord::new(
            "hook_path",
            CheckStatus::Ok,
            "shiibar-cc-hook is on PATH".to_string(),
            None,
        ));
    } else {
        checks.push(CheckRecord::new(
            "hook_path",
            CheckStatus::Fail,
            "shiibar-cc-hook is not on PATH".to_string(),
            Some("plugin/hooks/report.sh runs it; without it no hook reaches the daemon"),
        ));
    }
    if executable_on_path(path_env, CLI_EXECUTABLE).is_some() {
        checks.push(CheckRecord::new(
            "path",
            CheckStatus::Ok,
            "shiibar-cc is on PATH".to_string(),
            None,
        ));
    } else {
        checks.push(CheckRecord::new(
            "path",
            CheckStatus::Warn,
            "shiibar-cc is not on PATH".to_string(),
            Some("only needed to run shiibar-cc from a shell; the hooks do not use it"),
        ));
    }

    // TCC probe, once per supported terminal (§4.4): a terminal that isn't
    // running is skipped with `[info]` (folds to `ok` in JSON) rather than
    // probed, so doctor never pops a permission prompt for a terminal the
    // user doesn't use (§8.47).
    checks.push(tcc_check("tcc_iterm2", "iTerm2", iterm2::probe(runner)));
    checks.push(tcc_check(
        "tcc_apple_terminal",
        "Terminal.app",
        apple_terminal::probe(runner),
    ));
    checks.push(tcc_check("tcc_ghostty", "Ghostty", ghostty::probe(runner)));

    match spaces_reader.read().as_deref() {
        Some("0") => checks.push(CheckRecord::new(
            "spaces",
            CheckStatus::Warn,
            "\"switch to a Space with open windows\" is off (AppleSpacesSwitchOnActivate = 0)"
                .to_string(),
            Some(
                "System Settings > Desktop & Dock > turn on \"When switching to an \
                 application, switch to a Space with open windows for the application\"",
            ),
        )),
        // `1`, an unset key, and a failed read are all folded into ok: the
        // system default is on, and DESIGN.md §4.4 prefers a miss over a
        // false alarm here.
        _ => checks.push(CheckRecord::new(
            "spaces",
            CheckStatus::Ok,
            "\"switch to a Space with open windows\" is on (or unset, which defaults to on)"
                .to_string(),
            None,
        )),
    }

    checks
}

pub fn run_doctor(
    socket_path: &Path,
    settings_path: &Path,
    path_env: Option<&OsStr>,
    runner: &dyn AppleScriptRunner,
    spaces_reader: &dyn SpacesSettingReader,
) -> DoctorReport {
    let checks = run_doctor_checks(socket_path, settings_path, path_env, runner, spaces_reader);
    let exit_code = exit_code_for(&checks);
    let lines = checks.iter().map(CheckRecord::line).collect();
    DoctorReport { lines, exit_code }
}

/// The key `enabledPlugins` uses for the hooks plugin: `<plugin>@<marketplace>`
/// (DESIGN.md §4.1/§4.4/§8.19; both names are `shiibar-cc`).
const HOOKS_PLUGIN_KEY: &str = "shiibar-cc@shiibar-cc";

/// Checks whether the shiibar-cc hooks plugin is enabled, per DESIGN.md
/// §4.4: `settings.json` parses as JSON and its `enabledPlugins` object has
/// `HOOKS_PLUGIN_KEY` set to `true`. A missing file, unparseable JSON, or a
/// missing `enabledPlugins` object are all folded into "not installed" —
/// doctor has no finer-grained hint to offer for any of those cases. A read
/// error on an existing file is kept distinct (`Err`): "settings.json is
/// unreadable" needs a different remedy than "run /plugin install".
fn hooks_plugin_enabled(settings_path: &Path) -> std::io::Result<bool> {
    if !settings_path.exists() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(settings_path)?;
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Ok(false);
    };
    Ok(value
        .get("enabledPlugins")
        .and_then(|plugins| plugins.get(HOOKS_PLUGIN_KEY))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false))
}

/// The executable `plugin/hooks/report.sh` runs (§4.1).
const HOOK_EXECUTABLE: &str = "shiibar-cc-hook";
/// This CLI.
const CLI_EXECUTABLE: &str = "shiibar-cc";

fn executable_on_path(path_env: Option<&OsStr>, name: &str) -> Option<std::path::PathBuf> {
    let path_env = path_env?;
    std::env::split_paths(path_env)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use shiibar_cc_client::terminal::AppleScriptOutput;

    struct FakeRunner {
        output: AppleScriptOutput,
    }

    impl AppleScriptRunner for FakeRunner {
        fn run(&self, _script: &str) -> std::io::Result<AppleScriptOutput> {
            Ok(self.output.clone())
        }
    }

    /// Answers iTerm2's preliminary running query as running and every
    /// other script with `output`, so the iTerm2 probe script itself gets
    /// `output`.
    struct Iterm2RunningRunner {
        output: AppleScriptOutput,
    }

    impl AppleScriptRunner for Iterm2RunningRunner {
        fn run(&self, script: &str) -> std::io::Result<AppleScriptOutput> {
            if script == iterm2::build_running_script() {
                return Ok(out(true, "RUNNING\n", ""));
            }
            Ok(self.output.clone())
        }
    }

    fn out(success: bool, stdout: &str, stderr: &str) -> AppleScriptOutput {
        AppleScriptOutput {
            success,
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
        }
    }

    struct FakeSpacesReader {
        value: Option<String>,
    }

    impl SpacesSettingReader for FakeSpacesReader {
        fn read(&self) -> Option<String> {
            self.value.clone()
        }
    }

    /// Most tests in this file exercise something other than the spaces
    /// check, so they use this reader (explicit `1`, which is `ok`) to stay
    /// out of the way.
    fn spaces_on() -> FakeSpacesReader {
        FakeSpacesReader {
            value: Some("1".to_string()),
        }
    }

    #[test]
    fn daemon_absent_is_the_only_thing_that_sets_exit_code_1() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let report = run_doctor(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        assert_eq!(report.exit_code, exitcode::ERROR);
        assert!(report.lines.iter().any(|l| l.starts_with("[fail]")));
    }

    #[test]
    fn hooks_check_is_ok_only_when_the_plugin_key_is_true() {
        let dir = tempfile::tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#,
        )
        .unwrap();
        assert!(hooks_plugin_enabled(&settings_path).unwrap());
    }

    #[test]
    fn hooks_check_folds_every_not_installed_shape_into_the_same_result() {
        let dir = tempfile::tempdir().unwrap();

        // enabledPlugins present but the value is false.
        let disabled = dir.path().join("disabled.json");
        std::fs::write(
            &disabled,
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":false}}"#,
        )
        .unwrap();
        assert!(!hooks_plugin_enabled(&disabled).unwrap());

        // enabledPlugins present but missing our key.
        let other_plugin = dir.path().join("other-plugin.json");
        std::fs::write(&other_plugin, r#"{"enabledPlugins":{"some-other@mkt":true}}"#).unwrap();
        assert!(!hooks_plugin_enabled(&other_plugin).unwrap());

        // Valid JSON with no enabledPlugins object at all.
        let no_plugins_key = dir.path().join("no-plugins-key.json");
        std::fs::write(&no_plugins_key, r#"{"hooks":{}}"#).unwrap();
        assert!(!hooks_plugin_enabled(&no_plugins_key).unwrap());

        // Unparseable JSON.
        let invalid = dir.path().join("invalid.json");
        std::fs::write(&invalid, "not json").unwrap();
        assert!(!hooks_plugin_enabled(&invalid).unwrap());

        // File does not exist at all.
        let missing = dir.path().join("nope.json");
        assert!(!hooks_plugin_enabled(&missing).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn hooks_check_keeps_a_read_error_distinct_from_not_installed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let unreadable = dir.path().join("unreadable.json");
        std::fs::write(&unreadable, r#"{"enabledPlugins":{}}"#).unwrap();
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();

        assert!(hooks_plugin_enabled(&unreadable).is_err());
    }

    #[test]
    fn executable_on_path_finds_an_executable_by_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("shiibar-cc"), "#!/bin/sh\n").unwrap();
        let path_env = std::env::join_paths([dir.path()]).unwrap();
        assert!(executable_on_path(Some(&path_env), CLI_EXECUTABLE).is_some());
        assert!(executable_on_path(Some(&path_env), HOOK_EXECUTABLE).is_none());

        let other_dir = tempfile::tempdir().unwrap();
        let other_path_env = std::env::join_paths([other_dir.path()]).unwrap();
        assert!(executable_on_path(Some(&other_path_env), CLI_EXECUTABLE).is_none());
    }

    /// The PATH checks' statuses for a PATH holding `names`.
    fn path_checks(names: &[&str]) -> Vec<(&'static str, CheckStatus)> {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            std::fs::write(dir.path().join(name), "#!/bin/sh\n").unwrap();
        }
        let path_env = std::env::join_paths([dir.path()]).unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            Some(&path_env),
            &runner,
            &spaces_on(),
        )
        .into_iter()
        .filter(|c| c.id == "hook_path" || c.id == "path")
        .map(|c| (c.id, c.status))
        .collect()
    }

    #[test]
    fn a_missing_shiibar_cc_hook_fails_and_a_missing_shiibar_cc_only_warns() {
        // §4.4: the hook runs shiibar-cc-hook; shiibar-cc is not used by it.
        assert_eq!(
            path_checks(&["shiibar-cc-hook", "shiibar-cc"]),
            vec![("hook_path", CheckStatus::Ok), ("path", CheckStatus::Ok)]
        );
        assert_eq!(
            path_checks(&["shiibar-cc"]),
            vec![("hook_path", CheckStatus::Fail), ("path", CheckStatus::Ok)]
        );
        assert_eq!(
            path_checks(&["shiibar-cc-hook"]),
            vec![("hook_path", CheckStatus::Ok), ("path", CheckStatus::Warn)]
        );
    }

    #[test]
    fn tcc_denied_probe_is_a_warning_not_a_failing_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Iterm2RunningRunner {
            output: out(
                false,
                "",
                "Not authorized to send Apple events to iTerm2. (-1743)",
            ),
        };
        // Even with the daemon absent (exit 1) *and* TCC denied, doctor
        // still reports every line; only the daemon check moves the exit
        // code (§4.4 decision, see the M2 completion report).
        let report = run_doctor(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("Automation permission for iTerm2 is denied"))
        );
    }

    #[test]
    fn tcc_probes_each_supported_terminal_and_skips_the_ones_not_running() {
        // §4.4/§8.47: one TCC check per terminal; a terminal that isn't
        // running is `[info]` (skipped, not probed) in human output and folds
        // to `ok` in JSON. The FakeRunner answers NOT_RUNNING for both.
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let iterm2 = checks.iter().find(|c| c.id == "tcc_iterm2").expect("iterm2 tcc check");
        let apple = checks
            .iter()
            .find(|c| c.id == "tcc_apple_terminal")
            .expect("apple_terminal tcc check");
        assert_eq!(iterm2.status, CheckStatus::Info);
        assert_eq!(apple.status, CheckStatus::Info);
        assert!(iterm2.line().starts_with("[info]"));
        assert!(apple.line().contains("Terminal.app is not running"));
        let ghostty = checks.iter().find(|c| c.id == "tcc_ghostty").expect("ghostty tcc check");
        assert_eq!(ghostty.status, CheckStatus::Info);
        assert!(ghostty.line().contains("Ghostty is not running"));

        // All fold to `ok` in JSON (§4.4: the schema has no fourth value).
        let value: serde_json::Value = serde_json::from_str(&checks_to_json(&checks)).unwrap();
        let array = value["checks"].as_array().unwrap();
        for id in ["tcc_iterm2", "tcc_apple_terminal", "tcc_ghostty"] {
            let c = array.iter().find(|c| c["id"] == id).unwrap();
            assert_eq!(c["status"], "ok", "{id} not-running must fold to ok in JSON");
        }
    }

    #[test]
    fn tcc_iterm2_not_running_sends_only_the_running_query_to_iterm2() {
        // A script that uses iTerm2's terminology does not compile when
        // iTerm2 is not installed, so the iTerm2 probe script is sent only
        // after the running query reports a running iTerm2.
        let runner = GhosttyProbeRunner::new(out(true, "NOT_RUNNING\n", ""));
        let dir = tempfile::tempdir().unwrap();
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let iterm2_check = checks.iter().find(|c| c.id == "tcc_iterm2").expect("iterm2 tcc check");
        assert_eq!(iterm2_check.status, CheckStatus::Info);
        let scripts = runner.scripts.borrow();
        assert!(scripts.contains(&iterm2::build_running_script()));
        assert!(!scripts.contains(&iterm2::build_probe_script()));
    }

    // ---- tcc_ghostty (DESIGN.md §4.3 probe(), §4.4) ----

    /// Answers each terminal's probe by a marker in its script: iTerm2 and
    /// Terminal.app are not running, and Ghostty's version query gets
    /// `ghostty` (stdout on success, stderr on failure). Records every
    /// script so a test can check what was sent to Ghostty.
    struct GhosttyProbeRunner {
        ghostty: AppleScriptOutput,
        scripts: std::cell::RefCell<Vec<String>>,
    }

    impl GhosttyProbeRunner {
        fn new(ghostty: AppleScriptOutput) -> Self {
            GhosttyProbeRunner {
                ghostty,
                scripts: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn ghostty_scripts(&self) -> Vec<String> {
            self.scripts
                .borrow()
                .iter()
                .filter(|s| s.contains(r#"application "Ghostty""#))
                .cloned()
                .collect()
        }
    }

    impl AppleScriptRunner for GhosttyProbeRunner {
        fn run(&self, script: &str) -> std::io::Result<AppleScriptOutput> {
            self.scripts.borrow_mut().push(script.to_string());
            if script.contains(r#"application "Ghostty""#) {
                Ok(self.ghostty.clone())
            } else {
                Ok(out(true, "NOT_RUNNING\n", ""))
            }
        }
    }

    fn ghostty_check(runner: &GhosttyProbeRunner) -> CheckRecord {
        let dir = tempfile::tempdir().unwrap();
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            runner,
            &spaces_on(),
        );
        checks
            .into_iter()
            .find(|c| c.id == "tcc_ghostty")
            .expect("tcc_ghostty check present")
    }

    #[test]
    fn tcc_ghostty_running_and_answering_is_ok_after_one_guarded_version_query() {
        let runner = GhosttyProbeRunner::new(out(true, "VERSION:1.4.0\n", ""));
        let check = ghostty_check(&runner);
        assert_eq!(check.status, CheckStatus::Ok);
        assert_eq!(
            check.line(),
            "[ok]   osascript can control Ghostty (Automation permission granted)"
        );
        // One harmless query, guarded so a Ghostty that isn't running is
        // never launched (§4.3/§8.47).
        let scripts = runner.ghostty_scripts();
        assert_eq!(scripts.len(), 1);
        assert!(scripts[0].contains(r#"if application "Ghostty" is running"#));
        assert!(
            !scripts[0].contains("application id"),
            "a bundle-id reference fails the whole script when Ghostty is not installed"
        );
        assert!(
            !scripts[0].contains("tty of") && !scripts[0].contains("tty is"),
            "the probe never references the terminal tty property"
        );
    }

    #[test]
    fn tcc_ghostty_older_than_the_minimum_version_is_still_probed_as_granted() {
        // The version query is the probe; it answering at all means the
        // permission is granted, whatever the version.
        let runner = GhosttyProbeRunner::new(out(true, "VERSION:1.3.1\n", ""));
        assert_eq!(ghostty_check(&runner).status, CheckStatus::Ok);
    }

    #[test]
    fn tcc_ghostty_not_running_is_info_and_ok_in_json() {
        let runner = GhosttyProbeRunner::new(out(true, "NOT_RUNNING\n", ""));
        let check = ghostty_check(&runner);
        assert_eq!(check.status, CheckStatus::Info);
        assert_eq!(
            check.line(),
            "[info] Ghostty is not running; Automation permission not checked"
        );
        let json = serde_json::to_value(&check).unwrap();
        assert_eq!(json["status"], "ok");
    }

    #[test]
    fn tcc_ghostty_denied_is_a_warning_with_the_settings_hint() {
        let runner = GhosttyProbeRunner::new(out(
            false,
            "",
            "Not authorized to send Apple events to Ghostty. (-1743)",
        ));
        let check = ghostty_check(&runner);
        assert_eq!(check.status, CheckStatus::Warn);
        assert_eq!(
            check.line(),
            "[warn] osascript Automation permission for Ghostty is denied \
             (System Settings > Privacy & Security > Automation)"
        );
    }

    #[test]
    fn tcc_ghostty_comes_after_the_other_two_terminal_checks() {
        let dir = tempfile::tempdir().unwrap();
        let runner = GhosttyProbeRunner::new(out(true, "NOT_RUNNING\n", ""));
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let ids: Vec<&str> = checks.iter().map(|c| c.id).collect();
        let position = |id: &str| ids.iter().position(|i| *i == id).unwrap();
        assert!(position("tcc_iterm2") < position("tcc_apple_terminal"));
        assert!(position("tcc_apple_terminal") < position("tcc_ghostty"));
    }

    // ---- structured records / --json (DESIGN.md §4.4) ----

    #[test]
    fn human_line_reconstructs_summary_and_parenthetical_hint() {
        let denied = CheckRecord::new(
            "tcc",
            CheckStatus::Warn,
            "osascript Automation permission for iTerm2 is denied".to_string(),
            Some("System Settings > Privacy & Security > Automation"),
        );
        assert_eq!(
            denied.line(),
            "[warn] osascript Automation permission for iTerm2 is denied \
             (System Settings > Privacy & Security > Automation)"
        );

        let ok = CheckRecord::new(
            "path",
            CheckStatus::Ok,
            "shiibar-cc is on PATH".to_string(),
            None,
        );
        assert_eq!(ok.line(), "[ok]   shiibar-cc is on PATH");
    }

    #[test]
    fn info_status_serializes_as_ok_since_the_json_schema_has_no_fourth_value() {
        let record = CheckRecord::new(
            "tcc",
            CheckStatus::Info,
            "iTerm2 is not running; Automation permission not checked".to_string(),
            None,
        );
        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains(r#""status":"ok""#));
        // But the human tag stays distinct from a plain ok.
        assert!(record.line().starts_with("[info]"));
    }

    #[test]
    fn json_output_has_one_record_per_check_with_id_status_summary_hint() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let json = checks_to_json(&checks);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let array = value["checks"].as_array().unwrap();
        assert_eq!(array.len(), checks.len());

        let daemon = array
            .iter()
            .find(|c| c["id"] == "daemon")
            .expect("daemon check present");
        assert_eq!(daemon["status"], "fail");
        assert!(daemon["summary"].as_str().unwrap().contains("not reachable"));
        assert_eq!(
            daemon["hint"],
            "start it with `shiibar-ccd --foreground`"
        );

        let path_check = array
            .iter()
            .find(|c| c["id"] == "path")
            .expect("path check present");
        assert_eq!(path_check["status"], "warn");
        assert_eq!(
            path_check["hint"],
            "only needed to run shiibar-cc from a shell; the hooks do not use it"
        );

        let hook_path_check = array
            .iter()
            .find(|c| c["id"] == "hook_path")
            .expect("hook_path check present");
        assert_eq!(hook_path_check["status"], "fail");
    }

    #[test]
    fn json_exit_code_matches_human_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        assert_eq!(exit_code_for(&checks), exitcode::ERROR);

        let report = run_doctor(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        assert_eq!(report.exit_code, exit_code_for(&checks));
    }

    // ---- spaces check (DESIGN.md §4.4 / §7-1) ----

    #[test]
    fn spaces_explicit_off_is_a_warning_with_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let reader = FakeSpacesReader {
            value: Some("0".to_string()),
        };
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &reader,
        );
        let spaces = checks
            .iter()
            .find(|c| c.id == "spaces")
            .expect("spaces check present");
        assert_eq!(spaces.status, CheckStatus::Warn);
        assert!(spaces.hint.is_some());
    }

    #[test]
    fn spaces_explicit_on_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let reader = FakeSpacesReader {
            value: Some("1".to_string()),
        };
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &reader,
        );
        let spaces = checks
            .iter()
            .find(|c| c.id == "spaces")
            .expect("spaces check present");
        assert_eq!(spaces.status, CheckStatus::Ok);
    }

    #[test]
    fn spaces_unreadable_value_is_ok_not_a_false_alarm() {
        // DESIGN.md §4.4: the system default is on, so a missing key, a
        // failed `defaults` invocation, and a non-zero exit all fold into
        // `ok` — doctor prefers a miss over a false alarm here.
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let reader = FakeSpacesReader { value: None };
        let checks = run_doctor_checks(
            &dir.path().join("no-socket"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &reader,
        );
        let spaces = checks
            .iter()
            .find(|c| c.id == "spaces")
            .expect("spaces check present");
        assert_eq!(spaces.status, CheckStatus::Ok);
    }
}
