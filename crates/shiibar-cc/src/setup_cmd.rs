//! `shiibar-cc setup` (DESIGN.md §4.4): install or update the hooks plugin
//! through the Claude Code CLI. The cask's postflight and
//! `scripts/dev-install.sh` run this command, and people run it by hand when
//! that did not work, so the install/update logic lives in one place.
//!
//! The only subcommand that does not talk to the daemon: it reads
//! `~/.claude/settings.json` and runs `claude` itself, so it works without
//! the app running.
//!
//! Three branches on the `shiibar-cc@shiibar-cc` entry of `enabledPlugins`:
//!
//! 1. No entry (or no settings file): first install — add the marketplace,
//!    then install the plugin.
//! 2. Value `true` (enabled): refresh the hooks, so an app upgrade delivers
//!    them together with the app without depending on the marketplace
//!    auto-update setting (off by default for third-party marketplaces).
//!    Both commands are needed, in this order: `marketplace update` only
//!    refreshes the marketplace clone (the installed plugin stays at its old
//!    version), and `plugin update` only installs the newest version already
//!    present in that clone (DESIGN.md §8.28).
//! 3. Any other value (e.g. `false`): do nothing but say how to enable it —
//!    never re-enable or refresh a plugin that was deliberately disabled.

use crate::exitcode;
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The key `enabledPlugins` uses for the hooks plugin:
/// `<plugin>@<marketplace>` (DESIGN.md §4.1).
pub const PLUGIN_KEY: &str = "shiibar-cc@shiibar-cc";

const INSTALL_COMMANDS: [&[&str]; 2] = [
    &["plugin", "marketplace", "add", "bufferings/shiibar-cc"],
    &["plugin", "install", PLUGIN_KEY],
];

const UPDATE_COMMANDS: [&[&str]; 2] = [
    &["plugin", "marketplace", "update", "shiibar-cc"],
    &["plugin", "update", PLUGIN_KEY],
];

/// What `enabledPlugins` says about the hooks plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginEntry {
    /// No entry (or no settings file at all).
    Absent,
    /// The entry's value is `true`.
    Enabled,
    /// The entry has any other value.
    Disabled,
}

/// Reads the plugin's entry from `settings.json`, parsed as JSON. A missing
/// file is `Absent`; a file that cannot be read or parsed is an error (the
/// message names the file and the reason).
pub fn read_plugin_entry(settings_path: &Path) -> Result<PluginEntry, String> {
    let content = match std::fs::read_to_string(settings_path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(PluginEntry::Absent),
        Err(e) => return Err(format!("could not read {}: {e}", settings_path.display())),
    };
    let value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("could not parse {} as JSON: {e}", settings_path.display()))?;
    Ok(
        match value
            .get("enabledPlugins")
            .and_then(|plugins| plugins.get(PLUGIN_KEY))
        {
            None => PluginEntry::Absent,
            Some(serde_json::Value::Bool(true)) => PluginEntry::Enabled,
            Some(_) => PluginEntry::Disabled,
        },
    )
}

/// The `claude` to run: the first executable `claude` on `path_env`, else
/// `$HOME/.local/bin/claude` (where the Claude Code CLI's own installer puts
/// it). The fallback matters for the cask's postflight, which runs outside
/// the login shell, so PATH lacks what a shell's rc file adds.
pub fn resolve_claude(path_env: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let on_path = path_env.and_then(|path_env| {
        std::env::split_paths(path_env)
            .map(|dir| dir.join("claude"))
            .find(|p| is_executable_file(p))
    });
    on_path.or_else(|| {
        home.map(|home| home.join(".local/bin/claude"))
            .filter(|p| is_executable_file(p))
    })
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Runs one `claude` command and reports whether it exited 0. The real
/// runner lets the command write straight to the user's stdout and stderr;
/// tests inject a spy so no real `claude` ever runs.
pub trait ClaudeRunner {
    fn run(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool>;
}

/// Runs `claude` as a child process with inherited stdin, stdout and stderr.
pub struct ProcessRunner;

impl ClaudeRunner for ProcessRunner {
    fn run(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool> {
        Ok(std::process::Command::new(claude)
            .args(args)
            .status()?
            .success())
    }
}

/// The whole command. `claude` is the resolved CLI (`None` when none was
/// found). Returns the exit code: 0 when the branch's commands all
/// succeeded (or there was nothing to run), 1 otherwise, with the reason on
/// `err`.
pub fn run_setup(
    settings_path: &Path,
    claude: Option<&Path>,
    runner: &mut dyn ClaudeRunner,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let entry = match read_plugin_entry(settings_path) {
        Ok(entry) => entry,
        Err(message) => {
            let _ = writeln!(err, "shiibar-cc setup: {message}");
            return exitcode::ERROR;
        }
    };
    let commands = match entry {
        PluginEntry::Absent => INSTALL_COMMANDS,
        PluginEntry::Enabled => UPDATE_COMMANDS,
        PluginEntry::Disabled => {
            let _ = writeln!(
                out,
                "{PLUGIN_KEY} is disabled in {}; leaving it as it is.\nTo enable it, run:\n  claude plugin enable {PLUGIN_KEY}",
                settings_path.display()
            );
            return exitcode::OK;
        }
    };
    let Some(claude) = claude else {
        let _ = writeln!(
            err,
            "shiibar-cc setup: the Claude Code CLI (claude) was not found on PATH or at ~/.local/bin/claude"
        );
        return exitcode::ERROR;
    };
    for args in commands {
        let command_line = format!("claude {}", args.join(" "));
        match runner.run(claude, args) {
            Ok(true) => {}
            Ok(false) => {
                let _ = writeln!(err, "shiibar-cc setup: `{command_line}` failed");
                return exitcode::ERROR;
            }
            Err(e) => {
                let _ = writeln!(
                    err,
                    "shiibar-cc setup: could not run `{command_line}` ({}): {e}",
                    claude.display()
                );
                return exitcode::ERROR;
            }
        }
    }
    exitcode::OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records each command and answers from a script of results.
    struct SpyRunner {
        calls: Vec<(PathBuf, Vec<String>)>,
        results: Vec<std::io::Result<bool>>,
    }

    impl SpyRunner {
        fn succeeding() -> Self {
            Self::with_results(vec![])
        }

        fn with_results(results: Vec<std::io::Result<bool>>) -> Self {
            Self {
                calls: vec![],
                results,
            }
        }

        fn commands(&self) -> Vec<String> {
            self.calls.iter().map(|(_, args)| args.join(" ")).collect()
        }
    }

    impl ClaudeRunner for SpyRunner {
        fn run(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool> {
            self.calls.push((
                claude.to_path_buf(),
                args.iter().map(|a| a.to_string()).collect(),
            ));
            if self.results.is_empty() {
                Ok(true)
            } else {
                self.results.remove(0)
            }
        }
    }

    struct Outcome {
        code: i32,
        stdout: String,
        stderr: String,
    }

    fn setup(settings_path: &Path, claude: Option<&Path>, runner: &mut SpyRunner) -> Outcome {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_setup(settings_path, claude, runner, &mut out, &mut err);
        Outcome {
            code,
            stdout: String::from_utf8(out).unwrap(),
            stderr: String::from_utf8(err).unwrap(),
        }
    }

    fn settings_with(dir: &Path, json: &str) -> PathBuf {
        let path = dir.join("settings.json");
        std::fs::write(&path, json).unwrap();
        path
    }

    const CLAUDE: &str = "/Users/example/.local/bin/claude";

    #[test]
    fn no_settings_file_installs_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let mut runner = SpyRunner::succeeding();
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands(),
            [
                "plugin marketplace add bufferings/shiibar-cc",
                "plugin install shiibar-cc@shiibar-cc"
            ]
        );
        assert!(
            runner
                .calls
                .iter()
                .all(|(claude, _)| claude == Path::new(CLAUDE))
        );
    }

    #[test]
    fn no_entry_installs_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        for json in [
            r#"{}"#,
            r#"{"enabledPlugins":{}}"#,
            r#"{"enabledPlugins":{"other@example-marketplace":true}}"#,
        ] {
            let settings = settings_with(dir.path(), json);
            let mut runner = SpyRunner::succeeding();
            let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
            assert_eq!(outcome.code, exitcode::OK, "{json}: {}", outcome.stderr);
            assert_eq!(
                runner.commands(),
                [
                    "plugin marketplace add bufferings/shiibar-cc",
                    "plugin install shiibar-cc@shiibar-cc"
                ],
                "{json}"
            );
        }
    }

    #[test]
    fn an_enabled_plugin_is_updated_marketplace_first() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(
            dir.path(),
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#,
        );
        let mut runner = SpyRunner::succeeding();
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands(),
            [
                "plugin marketplace update shiibar-cc",
                "plugin update shiibar-cc@shiibar-cc"
            ]
        );
    }

    #[test]
    fn any_other_value_runs_nothing_and_prints_the_enable_command() {
        let dir = tempfile::tempdir().unwrap();
        for value in ["false", "null", r#""true""#, "1"] {
            let settings = settings_with(
                dir.path(),
                &format!(r#"{{"enabledPlugins":{{"shiibar-cc@shiibar-cc":{value}}}}}"#),
            );
            let mut runner = SpyRunner::succeeding();
            let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
            assert_eq!(outcome.code, exitcode::OK, "{value}");
            assert!(runner.calls.is_empty(), "{value}: {:?}", runner.commands());
            assert!(
                outcome.stdout.contains("is disabled"),
                "{value}: {}",
                outcome.stdout
            );
            assert!(
                outcome
                    .stdout
                    .contains("claude plugin enable shiibar-cc@shiibar-cc"),
                "{value}: {}",
                outcome.stdout
            );
            assert!(outcome.stderr.is_empty(), "{value}: {}", outcome.stderr);
        }
    }

    #[test]
    fn a_disabled_plugin_needs_no_claude() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(
            dir.path(),
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":false}}"#,
        );
        let mut runner = SpyRunner::succeeding();
        let outcome = setup(&settings, None, &mut runner);
        assert_eq!(outcome.code, exitcode::OK);
        assert!(
            outcome
                .stdout
                .contains("claude plugin enable shiibar-cc@shiibar-cc")
        );
    }

    #[test]
    fn without_claude_it_exits_1_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        for json in [
            None,
            Some(r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#),
        ] {
            let settings = match json {
                Some(json) => settings_with(dir.path(), json),
                None => dir.path().join("missing-settings.json"),
            };
            let mut runner = SpyRunner::succeeding();
            let outcome = setup(&settings, None, &mut runner);
            assert_eq!(outcome.code, exitcode::ERROR, "{json:?}");
            assert!(runner.calls.is_empty());
            assert!(
                outcome
                    .stderr
                    .contains("Claude Code CLI (claude) was not found"),
                "{json:?}: {}",
                outcome.stderr
            );
        }
    }

    #[test]
    fn a_failing_command_stops_the_rest_and_exits_1() {
        let dir = tempfile::tempdir().unwrap();

        // Install branch: the marketplace add fails, so install never runs.
        let mut runner = SpyRunner::with_results(vec![Ok(false)]);
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(
            runner.commands(),
            ["plugin marketplace add bufferings/shiibar-cc"]
        );
        assert!(
            outcome
                .stderr
                .contains("`claude plugin marketplace add bufferings/shiibar-cc` failed"),
            "{}",
            outcome.stderr
        );

        // Update branch: the second command fails.
        let settings = settings_with(
            dir.path(),
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#,
        );
        let mut runner = SpyRunner::with_results(vec![Ok(true), Ok(false)]);
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(runner.calls.len(), 2);
        assert!(
            outcome
                .stderr
                .contains("`claude plugin update shiibar-cc@shiibar-cc` failed"),
            "{}",
            outcome.stderr
        );
    }

    #[test]
    fn a_command_that_cannot_start_stops_the_rest_and_exits_1() {
        let dir = tempfile::tempdir().unwrap();
        let mut runner = SpyRunner::with_results(vec![Err(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        ))]);
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(runner.calls.len(), 1);
        assert!(
            outcome.stderr.contains("could not run"),
            "{}",
            outcome.stderr
        );
    }

    #[test]
    fn unparseable_settings_exit_1_without_running_anything() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(
            dir.path(),
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true"#,
        );
        let mut runner = SpyRunner::succeeding();
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::ERROR);
        assert!(runner.calls.is_empty());
        assert!(outcome.stdout.is_empty());
        assert!(
            outcome
                .stderr
                .starts_with("shiibar-cc setup: could not parse "),
            "{}",
            outcome.stderr
        );
        assert!(
            outcome.stderr.contains("settings.json as JSON"),
            "{}",
            outcome.stderr
        );
    }

    // ---- resolving `claude` ----

    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn claude_on_path_wins_over_the_home_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let home = dir.path().join("home");
        make_executable(&bin.join("claude"));
        make_executable(&home.join(".local/bin/claude"));
        let path_env = std::env::join_paths([dir.path().join("empty"), bin.clone()]).unwrap();
        assert_eq!(
            resolve_claude(Some(&path_env), Some(&home)),
            Some(bin.join("claude"))
        );
    }

    #[test]
    fn without_claude_on_path_the_home_fallback_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        make_executable(&home.join(".local/bin/claude"));
        let path_env = std::env::join_paths([dir.path().join("empty")]).unwrap();
        assert_eq!(
            resolve_claude(Some(&path_env), Some(&home)),
            Some(home.join(".local/bin/claude"))
        );
        assert_eq!(
            resolve_claude(None, Some(&home)),
            Some(home.join(".local/bin/claude"))
        );
    }

    #[test]
    fn a_non_executable_claude_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "not executable").unwrap();
        std::fs::create_dir_all(bin.join("sub/claude")).unwrap();
        let path_env = std::env::join_paths([bin.clone(), bin.join("sub")]).unwrap();
        assert_eq!(
            resolve_claude(Some(&path_env), Some(&dir.path().join("home"))),
            None
        );
        assert_eq!(resolve_claude(None, None), None);
    }
}
