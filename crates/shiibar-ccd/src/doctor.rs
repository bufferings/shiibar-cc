//! The `doctor` request (DESIGN.md §4.2, §4.4): the daemon / hooks
//! configuration / PATH (shiibar-cc-hook and shiibar-cc) / osascript TCC
//! permission / Space-switch-on-activate checks, all reported rather than
//! stopping at the first failure — the point is "which of these is
//! broken?". Every check target (the daemon's own `info`, the
//! `settings.json` path, the `PATH` search list, the AppleScript runner, the
//! Space-setting reader) is an explicit parameter, so this is unit-testable
//! without touching the real environment.
//!
//! The daemon check succeeds because the daemon is answering. The PATH
//! checks search the daemon process's PATH (the one the app passes when it
//! spawns the daemon, §4.5), which is not necessarily the PATH Claude Code
//! runs hooks with (§4.4).

use crate::terminal::{AppleScriptRunner, ProbeOutcome, TerminalError};
use crate::{apple_terminal, ghostty, iterm2};
use shiibar_cc_proto::{CheckStatus, DoctorCheck, InfoResponse};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

fn check(id: &str, status: CheckStatus, summary: String, hint: Option<&str>) -> DoctorCheck {
    DoctorCheck {
        id: id.to_string(),
        status,
        summary,
        hint: hint.map(str::to_string),
    }
}

/// What the checks read besides the AppleScript runner, which the daemon
/// shares with its other terminal operations.
pub struct DoctorEnv {
    /// The socket the daemon listens on (shown in the daemon check).
    pub socket_path: PathBuf,
    /// `$HOME/.claude/settings.json`.
    pub settings_path: PathBuf,
    /// The daemon process's `PATH`.
    pub path_env: Option<OsString>,
    pub spaces_reader: Box<dyn SpacesSettingReader + Send + Sync>,
}

/// Run every check with the daemon's own `info`.
pub fn run(env: &DoctorEnv, info: &InfoResponse, runner: &dyn AppleScriptRunner) -> Vec<DoctorCheck> {
    run_doctor_checks(
        info,
        &env.socket_path,
        &env.settings_path,
        env.path_env.as_deref(),
        runner,
        env.spaces_reader.as_ref(),
    )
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

/// One terminal's TCC-probe outcome as a `DoctorCheck` (§4.4). `id` is the
/// per-terminal check id; `name` is the human terminal name. NotRunning is
/// `info` (skipped, not a problem — §8.47); denial and other errors are
/// `warn`; granted is `ok`.
fn tcc_check(
    id: &'static str,
    name: &str,
    outcome: Result<ProbeOutcome, TerminalError>,
) -> DoctorCheck {
    match outcome {
        Ok(ProbeOutcome::Granted) => check(
            id,
            CheckStatus::Ok,
            format!("osascript can control {name} (Automation permission granted)"),
            None,
        ),
        Ok(ProbeOutcome::NotRunning) => check(
            id,
            CheckStatus::Info,
            format!("{name} is not running; Automation permission not checked"),
            None,
        ),
        Err(TerminalError::PermissionDenied) => check(
            id,
            CheckStatus::Warn,
            format!("osascript Automation permission for {name} is denied"),
            Some("System Settings > Privacy & Security > Automation"),
        ),
        Err(e) => check(
            id,
            CheckStatus::Warn,
            format!("could not probe {name}: {e}"),
            None,
        ),
    }
}

pub fn run_doctor_checks(
    info: &InfoResponse,
    socket_path: &Path,
    settings_path: &Path,
    path_env: Option<&OsStr>,
    runner: &dyn AppleScriptRunner,
    spaces_reader: &dyn SpacesSettingReader,
) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();

    // The daemon is answering this request, so it is reachable.
    checks.push(check(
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
        Some(ts) => checks.push(check(
            "last_report",
            CheckStatus::Ok,
            format!("last report received at {ts}"),
            None,
        )),
        None => checks.push(check(
            "last_report",
            CheckStatus::Warn,
            "daemon is up but has not received any report yet".to_string(),
            None,
        )),
    }

    match hooks_plugin_enabled(settings_path) {
        Ok(true) => checks.push(check(
            "hooks",
            CheckStatus::Ok,
            format!(
                "{HOOKS_PLUGIN_KEY} is enabled in {}",
                settings_path.display()
            ),
            None,
        )),
        Ok(false) => checks.push(check(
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
        Err(e) => checks.push(check(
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
        checks.push(check(
            "hook_path",
            CheckStatus::Ok,
            "shiibar-cc-hook is on PATH".to_string(),
            None,
        ));
    } else {
        checks.push(check(
            "hook_path",
            CheckStatus::Fail,
            "shiibar-cc-hook is not on PATH".to_string(),
            Some("plugin/hooks/report.sh runs it; without it no hook reaches the daemon"),
        ));
    }
    if executable_on_path(path_env, CLI_EXECUTABLE).is_some() {
        checks.push(check(
            "path",
            CheckStatus::Ok,
            "shiibar-cc is on PATH".to_string(),
            None,
        ));
    } else {
        checks.push(check(
            "path",
            CheckStatus::Warn,
            "shiibar-cc is not on PATH".to_string(),
            Some("only needed to run shiibar-cc from a shell; the hooks do not use it"),
        ));
    }

    // TCC probe, once per supported terminal (§4.4): a terminal that isn't
    // running is skipped with `info` rather than probed, so doctor never pops a permission prompt for a terminal the
    // user doesn't use (§8.47).
    checks.push(tcc_check("tcc_iterm2", "iTerm2", iterm2::probe(runner)));
    checks.push(tcc_check(
        "tcc_apple_terminal",
        "Terminal.app",
        apple_terminal::probe(runner),
    ));
    checks.push(tcc_check("tcc_ghostty", "Ghostty", ghostty::probe(runner)));

    match spaces_reader.read().as_deref() {
        Some("0") => checks.push(check(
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
        _ => checks.push(check(
            "spaces",
            CheckStatus::Ok,
            "\"switch to a Space with open windows\" is on (or unset, which defaults to on)"
                .to_string(),
            None,
        )),
    }

    checks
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
/// The CLI for people and scripts.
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
    use crate::terminal::AppleScriptOutput;

    /// The daemon's own `info` for the daemon and last-report checks.
    fn info() -> InfoResponse {
        InfoResponse {
            ok: true,
            version: "0.0.0-test".to_string(),
            started_at: 1_700_000_000,
            last_report_at: None,
        }
    }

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
    fn the_daemon_check_is_ok_because_the_daemon_is_answering() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let socket = dir.path().join("shiibar-ccd.sock");
        let checks = run_doctor_checks(
            &info(),
            &socket,
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let daemon = checks.iter().find(|c| c.id == "daemon").expect("daemon check present");
        assert_eq!(daemon.status, CheckStatus::Ok);
        assert_eq!(
            daemon.summary,
            format!("daemon reachable at {} (version 0.0.0-test, started_at 1700000000)", socket.display())
        );
        let last_report = checks.iter().find(|c| c.id == "last_report").expect("last_report check present");
        assert_eq!(last_report.status, CheckStatus::Warn);
        assert!(!checks.iter().any(|c| c.status == CheckStatus::Fail && c.id == "daemon"));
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
    fn path_checks(names: &[&str]) -> Vec<(String, CheckStatus)> {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            std::fs::write(dir.path().join(name), "#!/bin/sh\n").unwrap();
        }
        let path_env = std::env::join_paths([dir.path()]).unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        run_doctor_checks(
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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
            vec![("hook_path".to_string(), CheckStatus::Ok), ("path".to_string(), CheckStatus::Ok)]
        );
        assert_eq!(
            path_checks(&["shiibar-cc"]),
            vec![("hook_path".to_string(), CheckStatus::Fail), ("path".to_string(), CheckStatus::Ok)]
        );
        assert_eq!(
            path_checks(&["shiibar-cc-hook"]),
            vec![("hook_path".to_string(), CheckStatus::Ok), ("path".to_string(), CheckStatus::Warn)]
        );
    }

    #[test]
    fn tcc_denied_probe_is_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Iterm2RunningRunner {
            output: out(
                false,
                "",
                "Not authorized to send Apple events to iTerm2. (-1743)",
            ),
        };
        // A TCC denial is a warning: doctor still reports every line.
        let checks = run_doctor_checks(
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let iterm2 = checks.iter().find(|c| c.id == "tcc_iterm2").expect("iterm2 tcc check");
        assert_eq!(iterm2.status, CheckStatus::Warn);
        assert!(
            checks
                .iter()
                .any(|c| c.human_line().contains("Automation permission for iTerm2 is denied"))
        );
    }

    #[test]
    fn tcc_probes_each_supported_terminal_and_skips_the_ones_not_running() {
        // §4.4/§8.47: one TCC check per terminal; a terminal that isn't
        // running is `info` (skipped, not probed), `[info]` in human output.
        // The FakeRunner answers NOT_RUNNING for all of them.
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let checks = run_doctor_checks(
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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
        assert!(iterm2.human_line().starts_with("[info]"));
        assert!(apple.human_line().contains("Terminal.app is not running"));
        let ghostty = checks.iter().find(|c| c.id == "tcc_ghostty").expect("ghostty tcc check");
        assert_eq!(ghostty.status, CheckStatus::Info);
        assert!(ghostty.human_line().contains("Ghostty is not running"));

        // `info` is its own value on the wire (§4.4).
        let value = serde_json::to_value(&checks).unwrap();
        let array = value.as_array().unwrap();
        for id in ["tcc_iterm2", "tcc_apple_terminal", "tcc_ghostty"] {
            let c = array.iter().find(|c| c["id"] == id).unwrap();
            assert_eq!(c["status"], "info", "{id} not-running is info on the wire");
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
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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

    fn ghostty_check(runner: &GhosttyProbeRunner) -> DoctorCheck {
        let dir = tempfile::tempdir().unwrap();
        let checks = run_doctor_checks(
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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
            check.human_line(),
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
    fn tcc_ghostty_not_running_is_info_on_the_wire() {
        let runner = GhosttyProbeRunner::new(out(true, "NOT_RUNNING\n", ""));
        let check = ghostty_check(&runner);
        assert_eq!(check.status, CheckStatus::Info);
        assert_eq!(
            check.human_line(),
            "[info] Ghostty is not running; Automation permission not checked"
        );
        let json = serde_json::to_value(&check).unwrap();
        assert_eq!(json["status"], "info");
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
            check.human_line(),
            "[warn] osascript Automation permission for Ghostty is denied \
             (System Settings > Privacy & Security > Automation)"
        );
    }

    #[test]
    fn tcc_ghostty_comes_after_the_other_two_terminal_checks() {
        let dir = tempfile::tempdir().unwrap();
        let runner = GhosttyProbeRunner::new(out(true, "NOT_RUNNING\n", ""));
        let checks = run_doctor_checks(
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let ids: Vec<&str> = checks.iter().map(|c| c.id.as_str()).collect();
        let position = |id: &str| ids.iter().position(|i| *i == id).unwrap();
        assert!(position("tcc_iterm2") < position("tcc_apple_terminal"));
        assert!(position("tcc_apple_terminal") < position("tcc_ghostty"));
    }

    // ---- structured records (DESIGN.md §4.4) ----

    #[test]
    fn human_line_reconstructs_summary_and_parenthetical_hint() {
        let denied = check(
            "tcc",
            CheckStatus::Warn,
            "osascript Automation permission for iTerm2 is denied".to_string(),
            Some("System Settings > Privacy & Security > Automation"),
        );
        assert_eq!(
            denied.human_line(),
            "[warn] osascript Automation permission for iTerm2 is denied \
             (System Settings > Privacy & Security > Automation)"
        );

        let ok = check(
            "path",
            CheckStatus::Ok,
            "shiibar-cc is on PATH".to_string(),
            None,
        );
        assert_eq!(ok.human_line(), "[ok]   shiibar-cc is on PATH");
    }

    #[test]
    fn info_status_is_its_own_value_on_the_wire_and_in_the_human_tag() {
        let record = check(
            "tcc",
            CheckStatus::Info,
            "iTerm2 is not running; Automation permission not checked".to_string(),
            None,
        );
        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains(r#""status":"info""#));
        // The human tag is distinct from a plain ok.
        assert!(record.human_line().starts_with("[info]"));
    }

    #[test]
    fn the_wire_has_one_record_per_check_with_id_status_summary_hint() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner {
            output: out(true, "NOT_RUNNING\n", ""),
        };
        let checks = run_doctor_checks(
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
            &dir.path().join("settings.json"),
            None,
            &runner,
            &spaces_on(),
        );
        let value = serde_json::to_value(&checks).unwrap();
        let array = value.as_array().unwrap();
        assert_eq!(array.len(), checks.len());

        let daemon = array
            .iter()
            .find(|c| c["id"] == "daemon")
            .expect("daemon check present");
        assert_eq!(daemon["status"], "ok");
        assert!(daemon["summary"].as_str().unwrap().contains("reachable"));
        assert_eq!(daemon["hint"], serde_json::Value::Null);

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
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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
            &info(),
            &dir.path().join("shiibar-ccd.sock"),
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
