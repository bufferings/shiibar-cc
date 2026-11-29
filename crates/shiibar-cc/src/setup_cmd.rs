//! `shiibar-cc setup [--marketplace <source>]` (DESIGN.md §4.4): install or
//! update the hooks plugin through the Claude Code CLI. The cask's
//! postflight and `scripts/dev-install.sh` run this command, and people run
//! it by hand when that did not work, so the install/update logic lives in
//! one place.
//!
//! The only subcommand that does not talk to the daemon: it reads
//! `~/.claude/settings.json` and runs `claude` itself, so it works without
//! the app running.
//!
//! `<source>` is what `claude plugin marketplace add` gets: the GitHub
//! `owner/name` (default `bufferings/shiibar-cc`), or the absolute path of a
//! local checkout (`dev-install.sh` passes its own repository, so a source
//! build runs the hooks of the same tree as its binaries).
//!
//! Three branches on the `shiibar-cc@shiibar-cc` entry of `enabledPlugins`:
//!
//! 1. No entry (or no settings file): first install — add the marketplace,
//!    then install the plugin. A `shiibar-cc` marketplace already
//!    registered from another source is removed first.
//! 2. Value `true` (enabled): if the registered `shiibar-cc` marketplace
//!    comes from the requested source, refresh the hooks, so an app upgrade
//!    delivers them together with the app without depending on the
//!    marketplace auto-update setting (off by default for third-party
//!    marketplaces). Both commands are needed, in this order: `marketplace
//!    update` only refreshes the marketplace clone (the installed plugin
//!    stays at its old version), and `plugin update` only installs the
//!    newest version already present in that clone (DESIGN.md §8.28).
//!    Otherwise re-register it from the requested source: remove (which
//!    also uninstalls its plugin), add, install.
//! 3. Any other value (e.g. `false`): do nothing but say how to enable it —
//!    never re-enable or refresh a plugin that was deliberately disabled.

use crate::exitcode;
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// The key `enabledPlugins` uses for the hooks plugin:
/// `<plugin>@<marketplace>` (DESIGN.md §4.1).
pub const PLUGIN_KEY: &str = "shiibar-cc@shiibar-cc";

/// The marketplace name (`.claude-plugin/marketplace.json`).
const MARKETPLACE_NAME: &str = "shiibar-cc";

/// The source used when `--marketplace` is omitted.
pub const DEFAULT_MARKETPLACE: &str = "bufferings/shiibar-cc";

pub const USAGE: &str = "usage: shiibar-cc setup [--marketplace <source>]";

/// Where the `shiibar-cc` marketplace is added from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceSource {
    /// A GitHub repository, `owner/name`.
    GitHub(String),
    /// A local directory, as an absolute path.
    Directory(PathBuf),
}

impl MarketplaceSource {
    /// Interprets a `--marketplace` value: a value naming an existing
    /// directory (relative values resolve against `cwd`) is that directory,
    /// made absolute; anything else is a GitHub `owner/name`.
    pub fn from_arg(value: &str, cwd: &Path) -> Result<Self, String> {
        let path = Path::new(value);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        if !absolute.is_dir() {
            return Ok(Self::GitHub(value.to_string()));
        }
        // Drop `.` components, so `--marketplace .` registers the plain
        // directory path rather than one ending in `/.`.
        let absolute: PathBuf = absolute
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect();
        if absolute.to_str().is_none() {
            return Err(format!(
                "shiibar-cc setup: the marketplace path {} is not valid UTF-8",
                absolute.display()
            ));
        }
        Ok(Self::Directory(absolute))
    }

    /// The argument for `claude plugin marketplace add`.
    fn add_arg(&self) -> String {
        match self {
            Self::GitHub(repo) => repo.clone(),
            // `from_arg` only builds UTF-8 directory paths.
            Self::Directory(path) => path.to_string_lossy().into_owned(),
        }
    }
}

/// Parses `setup`'s arguments (everything after `setup`). An unknown
/// argument or a `--marketplace` without a value is an error carrying the
/// usage line.
pub fn parse_setup_args(args: &[String], cwd: &Path) -> Result<MarketplaceSource, String> {
    let mut value: Option<&str> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--marketplace" => match it.next() {
                Some(v) if !v.is_empty() => value = Some(v),
                _ => return Err(USAGE.to_string()),
            },
            _ => return Err(USAGE.to_string()),
        }
    }
    MarketplaceSource::from_arg(value.unwrap_or(DEFAULT_MARKETPLACE), cwd)
}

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

/// How the `shiibar-cc` marketplace is registered, compared with the
/// requested source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registration {
    /// No marketplace named `shiibar-cc`.
    None,
    /// Registered from the requested source.
    Same,
    /// Registered from another source — including a `source` kind other
    /// than `github` / `directory`, and a listing that cannot be parsed.
    Different,
}

/// Reads `claude plugin marketplace list --json` output (an array of
/// `{"name", "source", "repo" | "path", ...}`, DESIGN.md §7-5) and compares
/// the `shiibar-cc` entry's source with `wanted`. GitHub compares `repo`
/// with `owner/name`; a directory compares canonicalized paths (each side
/// falls back to its literal path when it cannot be canonicalized).
pub fn registration(list_json: &str, wanted: &MarketplaceSource) -> Registration {
    let Ok(serde_json::Value::Array(entries)) = serde_json::from_str(list_json) else {
        return Registration::Different;
    };
    let Some(entry) = entries
        .iter()
        .find(|e| e.get("name").and_then(|n| n.as_str()) == Some(MARKETPLACE_NAME))
    else {
        return Registration::None;
    };
    let field = |key: &str| entry.get(key).and_then(|v| v.as_str());
    let same = match (field("source"), wanted) {
        (Some("github"), MarketplaceSource::GitHub(repo)) => field("repo") == Some(repo.as_str()),
        (Some("directory"), MarketplaceSource::Directory(path)) => field("path")
            .is_some_and(|listed| canonical_or_literal(Path::new(listed)) == canonical_or_literal(path)),
        _ => false,
    };
    if same {
        Registration::Same
    } else {
        Registration::Different
    }
}

fn canonical_or_literal(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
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

/// Runs `claude` commands. The real runner lets each command write straight
/// to the user's stdout and stderr (except the stdout `capture` returns);
/// tests inject a spy so no real `claude` ever runs.
pub trait ClaudeRunner {
    /// Runs one command and reports whether it exited 0.
    fn run(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool>;
    /// Runs one command with its stdout captured (stderr still goes to the
    /// user) and reports whether it exited 0, with the captured stdout.
    fn capture(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<(bool, String)>;
}

/// Runs `claude` as a child process with inherited stdin and stderr, and
/// stdout inherited or captured.
pub struct ProcessRunner;

impl ClaudeRunner for ProcessRunner {
    fn run(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool> {
        Ok(std::process::Command::new(claude)
            .args(args)
            .status()?
            .success())
    }

    fn capture(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<(bool, String)> {
        let output = std::process::Command::new(claude)
            .args(args)
            .stderr(std::process::Stdio::inherit())
            .output()?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ))
    }
}

const LIST_COMMAND: &[&str] = &["plugin", "marketplace", "list", "--json"];

/// The whole command. `marketplace` is the requested source, `claude` the
/// resolved CLI (`None` when none was found). Returns the exit code: 0 when
/// the branch's commands all succeeded (or there was nothing to run), 1
/// otherwise, with the reason on `err`.
pub fn run_setup(
    settings_path: &Path,
    marketplace: &MarketplaceSource,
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
    if entry == PluginEntry::Disabled {
        let _ = writeln!(
            out,
            "{PLUGIN_KEY} is disabled in {}; leaving it as it is.\nTo enable it, run:\n  claude plugin enable {PLUGIN_KEY}",
            settings_path.display()
        );
        return exitcode::OK;
    }
    let Some(claude) = claude else {
        let _ = writeln!(
            err,
            "shiibar-cc setup: the Claude Code CLI (claude) was not found on PATH or at ~/.local/bin/claude"
        );
        return exitcode::ERROR;
    };

    let list_json = match runner.capture(claude, LIST_COMMAND) {
        Ok((true, stdout)) => stdout,
        result => {
            report_failure(err, claude, LIST_COMMAND, result.map(|(ok, _)| ok));
            return exitcode::ERROR;
        }
    };
    let registered = registration(&list_json, marketplace);

    let add_arg = marketplace.add_arg();
    let remove: &[&str] = &["plugin", "marketplace", "remove", MARKETPLACE_NAME];
    let add: &[&str] = &["plugin", "marketplace", "add", &add_arg];
    let install: &[&str] = &["plugin", "install", PLUGIN_KEY];
    let commands: Vec<&[&str]> = match (entry, registered) {
        (PluginEntry::Enabled, Registration::Same) => vec![
            &["plugin", "marketplace", "update", MARKETPLACE_NAME],
            &["plugin", "update", PLUGIN_KEY],
        ],
        (_, Registration::Different) => vec![remove, add, install],
        _ => vec![add, install],
    };
    for args in commands {
        let result = runner.run(claude, args);
        if !matches!(result, Ok(true)) {
            report_failure(err, claude, args, result);
            return exitcode::ERROR;
        }
    }
    exitcode::OK
}

/// Writes why a command failed: it exited non-zero, or it could not start.
fn report_failure(
    err: &mut dyn Write,
    claude: &Path,
    args: &[&str],
    result: std::io::Result<bool>,
) {
    let command_line = format!("claude {}", args.join(" "));
    let _ = match result {
        Err(e) => writeln!(
            err,
            "shiibar-cc setup: could not run `{command_line}` ({}): {e}",
            claude.display()
        ),
        Ok(_) => writeln!(err, "shiibar-cc setup: `{command_line}` failed"),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records each command and answers from a script of results (shared
    /// by `run` and `capture`, in call order); `capture` returns
    /// `list_stdout` as the command's stdout.
    struct SpyRunner {
        calls: Vec<(PathBuf, Vec<String>)>,
        results: Vec<std::io::Result<bool>>,
        list_stdout: String,
    }

    impl SpyRunner {
        /// Every command succeeds; the listing has no marketplaces.
        fn succeeding() -> Self {
            Self::listing("[]")
        }

        fn listing(list_stdout: &str) -> Self {
            Self {
                calls: vec![],
                results: vec![],
                list_stdout: list_stdout.to_string(),
            }
        }

        fn with_results(results: Vec<std::io::Result<bool>>) -> Self {
            Self {
                results,
                ..Self::succeeding()
            }
        }

        fn commands(&self) -> Vec<String> {
            self.calls.iter().map(|(_, args)| args.join(" ")).collect()
        }

        fn next_result(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool> {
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

    impl ClaudeRunner for SpyRunner {
        fn run(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<bool> {
            self.next_result(claude, args)
        }

        fn capture(&mut self, claude: &Path, args: &[&str]) -> std::io::Result<(bool, String)> {
            let ok = self.next_result(claude, args)?;
            Ok((ok, self.list_stdout.clone()))
        }
    }

    struct Outcome {
        code: i32,
        stdout: String,
        stderr: String,
    }

    fn github_default() -> MarketplaceSource {
        MarketplaceSource::GitHub(DEFAULT_MARKETPLACE.to_string())
    }

    fn setup(settings_path: &Path, claude: Option<&Path>, runner: &mut SpyRunner) -> Outcome {
        setup_from(settings_path, &github_default(), claude, runner)
    }

    fn setup_from(
        settings_path: &Path,
        marketplace: &MarketplaceSource,
        claude: Option<&Path>,
        runner: &mut SpyRunner,
    ) -> Outcome {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_setup(settings_path, marketplace, claude, runner, &mut out, &mut err);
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
    const ENABLED: &str = r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":true}}"#;
    const LIST: &str = "plugin marketplace list --json";
    const LISTED_GITHUB: &str = r#"[{"name":"shiibar-cc","source":"github","repo":"bufferings/shiibar-cc","installLocation":"/Users/example/.claude/plugins/marketplaces/shiibar-cc"}]"#;

    fn listed_directory(path: &Path) -> String {
        serde_json::json!([
            {"name": "other", "source": "github", "repo": "example-org/other"},
            {"name": "shiibar-cc", "source": "directory", "path": path, "installLocation": path},
        ])
        .to_string()
    }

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
                LIST,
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
                    LIST,
                    "plugin marketplace add bufferings/shiibar-cc",
                    "plugin install shiibar-cc@shiibar-cc"
                ],
                "{json}"
            );
        }
    }

    #[test]
    fn no_entry_with_the_same_source_registered_installs_without_removing() {
        let dir = tempfile::tempdir().unwrap();
        let mut runner = SpyRunner::listing(LISTED_GITHUB);
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands(),
            [
                LIST,
                "plugin marketplace add bufferings/shiibar-cc",
                "plugin install shiibar-cc@shiibar-cc"
            ]
        );
    }

    #[test]
    fn no_entry_with_another_source_registered_removes_it_first() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let mut runner = SpyRunner::listing(&listed_directory(&checkout));
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands(),
            [
                LIST,
                "plugin marketplace remove shiibar-cc",
                "plugin marketplace add bufferings/shiibar-cc",
                "plugin install shiibar-cc@shiibar-cc"
            ]
        );
    }

    #[test]
    fn an_enabled_plugin_from_the_same_source_is_updated_marketplace_first() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(dir.path(), ENABLED);
        let mut runner = SpyRunner::listing(LISTED_GITHUB);
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands(),
            [
                LIST,
                "plugin marketplace update shiibar-cc",
                "plugin update shiibar-cc@shiibar-cc"
            ]
        );
        // The listing itself is never shown.
        assert!(outcome.stdout.is_empty(), "{}", outcome.stdout);
    }

    #[test]
    fn an_enabled_plugin_from_the_same_directory_is_updated() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(dir.path(), ENABLED);
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        // The listing names the directory through a symlink; canonicalizing
        // both sides still matches it.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&checkout, &link).unwrap();
        let mut runner = SpyRunner::listing(&listed_directory(&link));
        let outcome = setup_from(
            &settings,
            &MarketplaceSource::Directory(checkout.clone()),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands(),
            [
                LIST,
                "plugin marketplace update shiibar-cc",
                "plugin update shiibar-cc@shiibar-cc"
            ]
        );
    }

    #[test]
    fn an_enabled_plugin_from_another_source_is_registered_again() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(dir.path(), ENABLED);
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        let checkout_add = format!("plugin marketplace add {}", checkout.display());
        let cases: Vec<(MarketplaceSource, String, String)> = vec![
            // GitHub requested, directory registered.
            (
                github_default(),
                listed_directory(&checkout),
                "plugin marketplace add bufferings/shiibar-cc".to_string(),
            ),
            // Directory requested, GitHub registered.
            (
                MarketplaceSource::Directory(checkout.clone()),
                LISTED_GITHUB.to_string(),
                checkout_add.clone(),
            ),
            // Another GitHub repository.
            (
                MarketplaceSource::GitHub("example-org/shiibar-cc".to_string()),
                LISTED_GITHUB.to_string(),
                "plugin marketplace add example-org/shiibar-cc".to_string(),
            ),
            // Another directory.
            (
                MarketplaceSource::Directory(checkout.clone()),
                listed_directory(&other),
                checkout_add.clone(),
            ),
        ];
        for (marketplace, listing, add) in cases {
            let mut runner = SpyRunner::listing(&listing);
            let outcome = setup_from(&settings, &marketplace, Some(Path::new(CLAUDE)), &mut runner);
            assert_eq!(outcome.code, exitcode::OK, "{listing}: {}", outcome.stderr);
            assert_eq!(
                runner.commands(),
                [
                    LIST,
                    "plugin marketplace remove shiibar-cc",
                    add.as_str(),
                    "plugin install shiibar-cc@shiibar-cc"
                ],
                "{marketplace:?} / {listing}"
            );
        }
    }

    #[test]
    fn an_enabled_plugin_without_a_registered_marketplace_is_installed_without_removing() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(dir.path(), ENABLED);
        for listing in [
            "[]",
            r#"[{"name":"other","source":"github","repo":"example-org/other"}]"#,
        ] {
            let mut runner = SpyRunner::listing(listing);
            let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
            assert_eq!(outcome.code, exitcode::OK, "{listing}: {}", outcome.stderr);
            assert_eq!(
                runner.commands(),
                [
                    LIST,
                    "plugin marketplace add bufferings/shiibar-cc",
                    "plugin install shiibar-cc@shiibar-cc"
                ],
                "{listing}"
            );
        }
    }

    #[test]
    fn an_unparseable_listing_or_unknown_source_counts_as_different() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(dir.path(), ENABLED);
        for listing in [
            "",
            "not json",
            r#"{"name":"shiibar-cc"}"#,
            r#"[{"name":"shiibar-cc","source":"git","url":"https://example.invalid/shiibar-cc.git"}]"#,
            r#"[{"name":"shiibar-cc","source":"github"}]"#,
        ] {
            let mut runner = SpyRunner::listing(listing);
            let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
            assert_eq!(outcome.code, exitcode::OK, "{listing}: {}", outcome.stderr);
            assert_eq!(
                runner.commands(),
                [
                    LIST,
                    "plugin marketplace remove shiibar-cc",
                    "plugin marketplace add bufferings/shiibar-cc",
                    "plugin install shiibar-cc@shiibar-cc"
                ],
                "{listing}"
            );
        }
    }

    #[test]
    fn a_failing_listing_stops_the_rest_and_exits_1() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(dir.path(), ENABLED);
        let mut runner = SpyRunner::with_results(vec![Ok(false)]);
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(runner.commands(), [LIST]);
        assert!(
            outcome
                .stderr
                .contains("`claude plugin marketplace list --json` failed"),
            "{}",
            outcome.stderr
        );

        let mut runner = SpyRunner::with_results(vec![Err(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        ))]);
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(runner.commands(), [LIST]);
        assert!(
            outcome.stderr.contains("could not run"),
            "{}",
            outcome.stderr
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
    fn a_disabled_plugin_ignores_a_different_source() {
        let dir = tempfile::tempdir().unwrap();
        let settings = settings_with(
            dir.path(),
            r#"{"enabledPlugins":{"shiibar-cc@shiibar-cc":false}}"#,
        );
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let mut runner = SpyRunner::listing(LISTED_GITHUB);
        let outcome = setup_from(
            &settings,
            &MarketplaceSource::Directory(checkout),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::OK);
        assert!(runner.calls.is_empty(), "{:?}", runner.commands());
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
        for json in [None, Some(ENABLED)] {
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
        let mut runner = SpyRunner::with_results(vec![Ok(true), Ok(false)]);
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(
            runner.commands(),
            [LIST, "plugin marketplace add bufferings/shiibar-cc"]
        );
        assert!(
            outcome
                .stderr
                .contains("`claude plugin marketplace add bufferings/shiibar-cc` failed"),
            "{}",
            outcome.stderr
        );

        // Update branch: the last command fails.
        let settings = settings_with(dir.path(), ENABLED);
        let mut runner = SpyRunner::with_results(vec![Ok(true), Ok(true), Ok(false)]);
        runner.list_stdout = LISTED_GITHUB.to_string();
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(runner.calls.len(), 3);
        assert!(
            outcome
                .stderr
                .contains("`claude plugin update shiibar-cc@shiibar-cc` failed"),
            "{}",
            outcome.stderr
        );

        // Re-register branch: the remove fails, so add never runs.
        let mut runner = SpyRunner::with_results(vec![Ok(true), Ok(false)]);
        runner.list_stdout = "not json".to_string();
        let outcome = setup(&settings, Some(Path::new(CLAUDE)), &mut runner);
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(
            runner.commands(),
            [LIST, "plugin marketplace remove shiibar-cc"]
        );
    }

    #[test]
    fn a_command_that_cannot_start_stops_the_rest_and_exits_1() {
        let dir = tempfile::tempdir().unwrap();
        let mut runner = SpyRunner::with_results(vec![
            Ok(true),
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        ]);
        let outcome = setup(
            &dir.path().join("settings.json"),
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::ERROR);
        assert_eq!(runner.calls.len(), 2);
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

    // ---- arguments ----

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn without_arguments_the_source_is_the_github_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(parse_setup_args(&[], dir.path()), Ok(github_default()));
    }

    #[test]
    fn a_value_that_is_not_a_directory_is_a_github_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            parse_setup_args(&args(&["--marketplace", "example-org/shiibar-cc"]), dir.path()),
            Ok(MarketplaceSource::GitHub("example-org/shiibar-cc".to_string()))
        );
        // A missing absolute path is not a directory either.
        let missing = dir.path().join("missing");
        let missing = missing.to_str().unwrap();
        assert_eq!(
            parse_setup_args(&args(&["--marketplace", missing]), dir.path()),
            Ok(MarketplaceSource::GitHub(missing.to_string()))
        );
    }

    #[test]
    fn an_absolute_directory_is_used_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        assert_eq!(
            parse_setup_args(
                &args(&["--marketplace", checkout.to_str().unwrap()]),
                Path::new("/nonexistent-cwd")
            ),
            Ok(MarketplaceSource::Directory(checkout))
        );
    }

    #[test]
    fn a_relative_directory_is_made_absolute_against_the_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("src/checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        for value in ["src/checkout", "./src/checkout", "src/./checkout/."] {
            assert_eq!(
                parse_setup_args(&args(&["--marketplace", value]), dir.path()),
                Ok(MarketplaceSource::Directory(checkout.clone())),
                "{value}"
            );
        }
        assert_eq!(
            parse_setup_args(&args(&["--marketplace", "."]), &checkout),
            Ok(MarketplaceSource::Directory(checkout.clone()))
        );
        // The same relative value from another cwd is not a directory.
        assert_eq!(
            parse_setup_args(&args(&["--marketplace", "src/checkout"]), &checkout),
            Ok(MarketplaceSource::GitHub("src/checkout".to_string()))
        );
    }

    #[test]
    fn a_directory_source_is_passed_to_marketplace_add_as_its_absolute_path() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let marketplace = parse_setup_args(&args(&["--marketplace", "checkout"]), dir.path()).unwrap();
        let mut runner = SpyRunner::succeeding();
        let outcome = setup_from(
            &dir.path().join("settings.json"),
            &marketplace,
            Some(Path::new(CLAUDE)),
            &mut runner,
        );
        assert_eq!(outcome.code, exitcode::OK, "{}", outcome.stderr);
        assert_eq!(
            runner.commands()[1],
            format!("plugin marketplace add {}", checkout.display())
        );
    }

    #[test]
    fn bad_arguments_are_a_usage_error() {
        let dir = tempfile::tempdir().unwrap();
        for bad in [
            &["--marketplace"][..],
            &["--marketplace", ""],
            &["--json"],
            &["bufferings/shiibar-cc"],
            &["--marketplace", "bufferings/shiibar-cc", "extra"],
            &["--marketplace=bufferings/shiibar-cc"],
        ] {
            assert_eq!(
                parse_setup_args(&args(bad), dir.path()),
                Err(USAGE.to_string()),
                "{bad:?}"
            );
        }
    }

    // ---- comparing sources ----

    #[test]
    fn registration_compares_github_repo_and_directory_path() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let github = github_default();
        let directory = MarketplaceSource::Directory(checkout.clone());
        assert_eq!(registration(LISTED_GITHUB, &github), Registration::Same);
        assert_eq!(registration(LISTED_GITHUB, &directory), Registration::Different);
        assert_eq!(
            registration(&listed_directory(&checkout), &directory),
            Registration::Same
        );
        assert_eq!(
            registration(&listed_directory(&checkout), &github),
            Registration::Different
        );
        // A path that cannot be canonicalized compares literally.
        let missing = dir.path().join("missing");
        assert_eq!(
            registration(
                &listed_directory(&missing),
                &MarketplaceSource::Directory(missing.clone())
            ),
            Registration::Same
        );
        assert_eq!(
            registration(&listed_directory(&missing), &directory),
            Registration::Different
        );
        assert_eq!(registration("[]", &github), Registration::None);
        assert_eq!(registration("garbage", &github), Registration::Different);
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
