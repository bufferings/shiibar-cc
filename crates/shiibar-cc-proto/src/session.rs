//! Facts about the session a hook runs in, and the target helpers the
//! daemon's target classification shares with the reconcile gather.
//!
//! - The ancestor walk (§4.1) and the non-interactive entrypoint rule
//!   (§8.67) are used by `shiibar-cc-hook`, which collects these values
//!   inside the session, and by the daemon, which decides on them.
//!   `shiibar-cc subscribe` runs the same walk (through `shiibar-cc-hook`'s
//!   process lookup) for its `exclude_pid` (§4.4).
//! - `process_target_for_pid`, `GHOSTTY_MIN_VERSION` and
//!   `parse_version_triple` are shared by the daemon's target classification
//!   (§4.1) and the reconcile gather / Ghostty module in `shiibar-cc-client`,
//!   so both sides derive the same strings and apply the same version rule.

/// The `entrypoint` value Claude Code records for a session started
/// non-interactively (`claude -p`): in the hook's `$CLAUDE_CODE_ENTRYPOINT`,
/// in `~/.claude/sessions/<pid>.json`, and on transcript lines (§7-13).
/// Such sessions are neither tracked nor listed as conversations (§8.67).
/// It is the only value treated this way: hiding a session whose value is
/// unknown would leave no visible reason why it is missing (§8.67).
pub const NON_INTERACTIVE_ENTRYPOINT: &str = "sdk-cli";

/// Whether an `entrypoint` value marks a session started non-interactively.
/// A missing, empty or any other value does not. For a hook this is
/// `$CLAUDE_CODE_ENTRYPOINT`: `shiibar-cc-hook` skips the ancestor walk on a
/// match, and the daemon does nothing with such a hook request, SessionEnd
/// included (§4.1). The reconcile gather applies it to the sessions
/// registry's value (§3.5). Takes the value rather than reading the
/// environment so the rule stays a pure function.
pub fn is_non_interactive_entrypoint(entrypoint: Option<&str>) -> bool {
    entrypoint == Some(NON_INTERACTIVE_ENTRYPOINT)
}

/// The first ancestor of the hook process that has a controlling terminal
/// (§4.1): in practice the `claude` process running the session. Its pid and
/// tty are carried on the `hook` request (§4.2); the daemon uses the pid as
/// the entry's pid and the `process:` key, and the tty as the
/// `apple-terminal:` / `ghostty:` key (§2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllingProcess {
    pub pid: u32,
    /// Absolute tty path (`/dev/ttysNNN`).
    pub tty: String,
}

/// Minimum Ghostty version whose AppleScript `terminal` exposes `tty`
/// (§9/§7-8). Older Ghostty sessions get a `process:` target.
pub const GHOSTTY_MIN_VERSION: (u64, u64, u64) = (1, 4, 0);

/// Maximum number of ancestry hops the controlling-terminal walk takes
/// before giving up (§9: 10 steps; §4.1).
pub const MAX_ANCESTOR_WALK_STEPS: usize = 10;

/// The `process:<pid>` target (§2) for a session no supported terminal's
/// target could be derived for. Shared by the daemon's classification of a
/// hook request (keyed by the ancestor walk's pid — §4.1) and the reconcile
/// gather (keyed by the `claude agents` pid — §3.5), so both derive the same
/// string for the same `claude` process.
pub fn process_target_for_pid(pid: u32) -> String {
    format!("process:{pid}")
}

/// Parse a terminal version string as a `major.minor.patch` triple (§4.1):
/// only the part before the first `-` or `+` counts, so a non-release build
/// such as `1.4.0-main+abc1234` reads as `(1, 4, 0)`. Anything that isn't
/// exactly three dot-separated decimal numbers there yields `None`.
pub fn parse_version_triple(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.');
    let mut number = || -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let triple = (number()?, number()?, number()?);
    parts.next().is_none().then_some(triple)
}

/// One process's parent pid and controlling tty, as seen by the ancestor
/// walk. Injected so `controlling_process_from_ancestor_walk` stays a pure
/// function (the real lookup — libproc — lives in `shiibar-cc-hook`, §4.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    /// Parent process id.
    pub ppid: i32,
    /// Controlling tty as an absolute path (`/dev/ttysNNN`), or `None` when
    /// the process has no controlling terminal (`??` in `ps`, §7-7 — true of
    /// the hook process itself and of `report.sh`'s shell).
    pub tty: Option<String>,
}

/// Find the process a hook is running under by walking from `start_pid`
/// toward the process tree root, following each process's parent pid, and
/// returning the pid and controlling tty of the **first process that has a
/// controlling terminal** (§4.1). The hook process and its shell are
/// detached from the terminal, so the walk normally stops a couple of hops
/// up, at the `claude` process (§7-7/§7-8/§7-9). Bounded to
/// `MAX_ANCESTOR_WALK_STEPS` hops (§9); returns `None` — the session has no
/// terminal, as far as the walk can tell — if no controlling terminal is
/// found within the limit, or if the chain dead-ends (a process the lookup
/// can't resolve, or reaching the tree root).
pub fn controlling_process_from_ancestor_walk(
    start_pid: i32,
    lookup: impl Fn(i32) -> Option<ProcInfo>,
) -> Option<ControllingProcess> {
    let mut pid = start_pid;
    for _ in 0..MAX_ANCESTOR_WALK_STEPS {
        let info = lookup(pid)?;
        if let Some(tty) = info.tty.filter(|t| !t.is_empty()) {
            return Some(ControllingProcess {
                pid: u32::try_from(pid).ok()?,
                tty,
            });
        }
        // A non-positive or self-referential parent means we've hit the
        // tree root (pid 1 / 0) or a cycle — stop rather than loop.
        if info.ppid <= 0 || info.ppid == pid {
            return None;
        }
        pid = info.ppid;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // Non-interactive sessions (§4.1/§8.67).

    #[test]
    fn sdk_cli_entrypoint_is_non_interactive() {
        assert!(is_non_interactive_entrypoint(Some("sdk-cli")));
    }

    #[test]
    fn missing_empty_and_other_entrypoints_are_not_non_interactive() {
        for value in [
            None,
            Some(""),
            Some("cli"),
            Some("claude-vscode"),
            Some("some-future-entrypoint"),
            Some("SDK-CLI"),
            Some(" sdk-cli"),
        ] {
            assert!(!is_non_interactive_entrypoint(value), "{value:?}");
        }
    }

    #[test]
    fn parse_version_triple_reads_release_and_non_release_versions() {
        assert_eq!(parse_version_triple("1.4.0"), Some((1, 4, 0)));
        assert_eq!(parse_version_triple("1.4.0-main+abc1234"), Some((1, 4, 0)));
        assert_eq!(parse_version_triple("1.3.1"), Some((1, 3, 1)));
        assert_eq!(parse_version_triple("10.20.30+meta"), Some((10, 20, 30)));
        assert_eq!(parse_version_triple("1.4"), None);
        assert_eq!(parse_version_triple("1.4.0.0"), None);
        assert_eq!(parse_version_triple("-1.4.0"), None);
        assert_eq!(parse_version_triple(""), None);
    }

    // controlling_process_from_ancestor_walk (§4.1) — pure-function unit
    // tests. The process table is injected as a map, so no real process is
    // inspected.

    use std::collections::HashMap;

    fn walk(table: &HashMap<i32, ProcInfo>, start: i32) -> Option<ControllingProcess> {
        controlling_process_from_ancestor_walk(start, |pid| table.get(&pid).cloned())
    }

    fn found(pid: u32, tty: &str) -> Option<ControllingProcess> {
        Some(ControllingProcess { pid, tty: tty.into() })
    }

    #[test]
    fn ancestor_walk_returns_the_pid_and_tty_of_the_first_ancestor_with_a_controlling_tty() {
        // §7-7 chain: hook sh (no tty) -> claude (ttys006) -> zsh -> ...
        let table = HashMap::from([
            (100, ProcInfo { ppid: 90, tty: None }), // the hook process itself
            (90, ProcInfo { ppid: 80, tty: None }),  // report.sh's shell (??)
            (80, ProcInfo { ppid: 70, tty: Some("/dev/ttys006".into()) }), // claude
            (70, ProcInfo { ppid: 1, tty: Some("/dev/ttys006".into()) }),  // zsh
        ]);
        assert_eq!(walk(&table, 100), found(80, "/dev/ttys006"));
    }

    #[test]
    fn ancestor_walk_from_a_nested_claude_reaches_the_parent_claude() {
        // §4.1/§7-9: a `claude -p` started by a running session's Bash tool
        // has no controlling terminal either, so the walk passes through it
        // and takes the parent `claude`'s pid and tty.
        let table = HashMap::from([
            (500, ProcInfo { ppid: 490, tty: None }), // the child's hook process
            (490, ProcInfo { ppid: 480, tty: None }), // the child's hook shell
            (480, ProcInfo { ppid: 470, tty: None }), // child claude -p
            (470, ProcInfo { ppid: 460, tty: None }), // Bash tool shell
            (460, ProcInfo { ppid: 450, tty: Some("/dev/ttys005".into()) }), // parent claude
            (450, ProcInfo { ppid: 1, tty: Some("/dev/ttys005".into()) }),   // login shell
        ]);
        assert_eq!(walk(&table, 500), found(460, "/dev/ttys005"));
    }

    #[test]
    fn ancestor_walk_uses_the_start_process_tty_when_it_already_has_one() {
        let table = HashMap::from([(80, ProcInfo { ppid: 70, tty: Some("/dev/ttys006".into()) })]);
        assert_eq!(walk(&table, 80), found(80, "/dev/ttys006"));
    }

    #[test]
    fn ancestor_walk_drops_when_the_chain_reaches_the_tree_root_without_a_tty() {
        // Every ancestor detached from a terminal, up to launchd (ppid 0).
        let table = HashMap::from([
            (100, ProcInfo { ppid: 50, tty: None }),
            (50, ProcInfo { ppid: 1, tty: None }),
            (1, ProcInfo { ppid: 0, tty: None }),
        ]);
        assert_eq!(walk(&table, 100), None);
    }

    #[test]
    fn ancestor_walk_drops_when_the_lookup_cannot_resolve_a_pid() {
        // A dead-end (reparented / exited ancestor the lookup can't see):
        // stop and drop rather than guess.
        let table = HashMap::from([(100, ProcInfo { ppid: 999, tty: None })]);
        assert_eq!(walk(&table, 100), None);
    }

    #[test]
    fn ancestor_walk_drops_when_no_tty_is_found_within_the_step_limit() {
        // A chain longer than MAX_ANCESTOR_WALK_STEPS where the tty only
        // appears past the limit: the walk gives up (drop) before reaching it.
        let mut table = HashMap::new();
        let deep_tty_pid = MAX_ANCESTOR_WALK_STEPS as i32 + 5;
        for pid in 1..=deep_tty_pid {
            let tty = (pid == deep_tty_pid).then(|| "/dev/ttys006".to_string());
            table.insert(pid, ProcInfo { ppid: pid + 1, tty });
        }
        assert_eq!(
            walk(&table, 1),
            None,
            "a tty beyond the {MAX_ANCESTOR_WALK_STEPS}-hop limit must not be found"
        );
    }

    #[test]
    fn ancestor_walk_finds_a_tty_exactly_at_the_step_limit() {
        // Boundary: a tty on the process reached by the last allowed hop is
        // still found (the limit is inclusive of that many lookups).
        let mut table = HashMap::new();
        for step in 0..MAX_ANCESTOR_WALK_STEPS {
            let pid = step as i32 + 1;
            let is_last = step == MAX_ANCESTOR_WALK_STEPS - 1;
            let tty = is_last.then(|| "/dev/ttys006".to_string());
            table.insert(pid, ProcInfo { ppid: pid + 1, tty });
        }
        assert_eq!(walk(&table, 1), found(MAX_ANCESTOR_WALK_STEPS as u32, "/dev/ttys006"));
    }

    #[test]
    fn ancestor_walk_stops_on_a_self_referential_parent() {
        let table = HashMap::from([(100, ProcInfo { ppid: 100, tty: None })]);
        assert_eq!(walk(&table, 100), None);
    }
}
