//! From a `hook` request to the report the state machine applies (§4.1).
//!
//! `shiibar-cc-hook` sends only what it can collect inside the session (the
//! hook JSON, the event name, the ancestor walk's pid and tty, four
//! environment variables — §4.2). Every decision on those values is made
//! here: whether to do anything at all (`decide`), the target (the
//! classification by environment variables, `derive_target`), and the
//! extracted, processed and truncated fields (`build_report`). The result,
//! a `ReportPayload`, is what `transitions` and `merge` apply (§3.4/§3.6).

use shiibar_cc_proto::session::{
    ControllingProcess, GHOSTTY_MIN_VERSION, is_non_interactive_entrypoint, parse_version_triple,
    process_target_for_pid,
};
use shiibar_cc_proto::{HookEnv, HookEvent, HookRequest, NotificationType, SessionStartSource};
use serde_json::Value;

/// prompt / task display truncation (§9): first 80 **characters**, not bytes.
pub const TASK_TRUNCATE_CHARS: usize = 80;

/// `last_assistant_message` display truncation (§9): first 200
/// **characters**, not bytes — same char-boundary care as `TASK_TRUNCATE_CHARS`.
pub const LAST_ASSISTANT_MESSAGE_TRUNCATE_CHARS: usize = 200;

/// A UserPromptSubmit whose prompt starts with this prefix is Claude Code's
/// automatic wake-up delivering a background-agent completion to the parent
/// session, not a user request (§3.6). It must drive the status transition
/// as usual but must NOT overwrite `task`: omitting the prompt from the
/// report here lets the "task is only updated by prompt-carrying reports"
/// rule do the rest.
pub const TASK_NOTIFICATION_PREFIX: &str = "<task-notification>";

/// A hook's report as the state machine applies it (§3.4/§3.6): built by
/// `build_report` from a `hook` request. Not a wire type.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportPayload {
    pub event: HookEvent,
    /// The session's prefixed target (§2/§4.1). Always present, except on a
    /// `SessionEnd` whose hook found no process with a controlling terminal:
    /// closing a terminal window detaches the `claude` process from its
    /// terminal before its SessionEnd hook runs, so no target can be
    /// derived, and the entry is matched by `session_id` alone (§3.6).
    pub target: Option<String>,
    pub session_id: String,
    pub cwd: String,
    pub transcript_path: Option<String>,
    /// The hook's timestamp, display-only (§3.6).
    pub ts: i64,
    pub source: Option<SessionStartSource>,
    pub notification_type: Option<NotificationType>,
    pub message: Option<String>,
    /// Already truncated to 80 chars; absent on a task-notification wake-up.
    pub prompt: Option<String>,
    /// Real shape still unverified (§7-2c). Only emptiness is used by the
    /// state machine.
    pub background_tasks: Option<Vec<Value>>,
    /// Stop's `last_assistant_message` (§4.1/§9), Markdown-stripped and
    /// truncated to 200 chars.
    pub last_assistant_message: Option<String>,
    /// pid of the `claude` process running this session (the ancestor
    /// walk's result, §4.1). `None` means "pid unknown" (§3.6).
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractError(pub String);

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ExtractError {}

/// What the daemon does with one `hook` request (§4.1).
#[derive(Debug, Clone, PartialEq)]
pub enum HookDecision {
    /// Apply this report (§3.4/§3.6).
    Apply(ReportPayload),
    /// A session started non-interactively (`$CLAUDE_CODE_ENTRYPOINT` is
    /// `sdk-cli`): not tracked, so nothing is done, SessionEnd included
    /// (§8.67).
    NonInteractive,
    /// The ancestor walk found no controlling terminal and the event is not
    /// SessionEnd: a session with no terminal is not tracked (§8.66).
    NoTerminal,
    /// The hook JSON lacks what a report needs (a non-empty `session_id` or
    /// `cwd`): nothing is done.
    Invalid(ExtractError),
}

/// Decide what to do with a `hook` request, in the order of §4.1: a
/// non-interactive session is ignored; without the walk's pid and tty only
/// a SessionEnd is applied (without a target); otherwise the target is
/// derived from the environment and the fields are extracted.
pub fn decide(hook: &HookRequest) -> HookDecision {
    if is_non_interactive_entrypoint(hook.env.claude_code_entrypoint.as_deref()) {
        return HookDecision::NonInteractive;
    }
    // The walk's result is the pair; either half missing (or an empty tty)
    // means no controlling process was found.
    let controlling = match (hook.pid, hook.tty.as_deref()) {
        (Some(pid), Some(tty)) if !tty.is_empty() => Some(ControllingProcess {
            pid,
            tty: tty.to_string(),
        }),
        _ => None,
    };
    match build_report(hook.event, &hook.payload, &hook.env, controlling.as_ref(), hook.ts) {
        Ok(Some(report)) => HookDecision::Apply(report),
        Ok(None) => HookDecision::NoTerminal,
        Err(e) => HookDecision::Invalid(e),
    }
}

/// Build the report for `event` from the hook JSON `raw`.
///
/// `controlling` is the result of the hook's ancestor walk (§4.1). `None`
/// means no ancestor with a controlling terminal was found within the walk
/// limit: the session has no terminal (an editor extension, a background
/// job, ...) and is not tracked (§8.66), so this returns `Ok(None)` —
/// "do nothing" — for every event except `SessionEnd`. Closing a terminal
/// window detaches the `claude` process from its terminal before its
/// SessionEnd hook runs, so that SessionEnd is still applied, without a
/// target and without a pid, whatever the environment claims; the daemon
/// matches it by `session_id` (§3.6).
///
/// Otherwise the report always has a target (see `derive_target` for the
/// rule) and always carries the controlling process's pid.
///
/// `now` is the report timestamp (epoch seconds) — display-only (§3.6),
/// supplied by the caller so this function stays a pure fn.
pub fn build_report(
    event: HookEvent,
    raw: &Value,
    env: &HookEnv,
    controlling: Option<&ControllingProcess>,
    now: i64,
) -> Result<Option<ReportPayload>, ExtractError> {
    let (target, pid) = match controlling {
        Some(controlling) => (Some(derive_target(env, controlling)), Some(controlling.pid)),
        None if event == HookEvent::SessionEnd => (None, None),
        None => return Ok(None),
    };

    let session_id = str_field(raw, "session_id")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ExtractError("hook JSON missing non-empty session_id".to_string()))?;
    let cwd = str_field(raw, "cwd")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ExtractError("hook JSON missing non-empty cwd".to_string()))?;
    let transcript_path = str_field(raw, "transcript_path");

    let source = parse_enum_field::<SessionStartSource>(raw, "source")?;
    let notification_type = parse_enum_field::<NotificationType>(raw, "notification_type")?;
    let message = str_field(raw, "message");
    // Task-notification wake-ups keep the event (status transition) but
    // drop the prompt (no task overwrite, §3.6).
    let prompt = str_field(raw, "prompt")
        .filter(|p| !p.starts_with(TASK_NOTIFICATION_PREFIX))
        .map(|p| truncate_chars(&p, TASK_TRUNCATE_CHARS));
    let background_tasks = raw
        .get("background_tasks")
        .and_then(|v| v.as_array())
        .cloned();
    // Markdown is stripped *before* the char truncation below (§4.1) so the
    // 200-char budget is spent on display text, not markup.
    let last_assistant_message = str_field(raw, "last_assistant_message")
        .map(|m| truncate_chars(&strip_markdown(&m), LAST_ASSISTANT_MESSAGE_TRUNCATE_CHARS));

    Ok(Some(ReportPayload {
        event,
        target,
        session_id,
        cwd,
        transcript_path,
        ts: now,
        source,
        notification_type,
        message,
        prompt,
        background_tasks,
        last_assistant_message,
        pid,
    }))
}

/// The value of `$TERM_PROGRAM` that means "running directly inside iTerm2"
/// (§4.1/§7-1).
const ITERM_TERM_PROGRAM: &str = "iTerm.app";

/// The value of `$TERM_PROGRAM` that means "running directly inside
/// Terminal.app" (§4.1/§7-7).
const APPLE_TERMINAL_TERM_PROGRAM: &str = "Apple_Terminal";

/// The value of `$TERM_PROGRAM` that means "running directly inside
/// Ghostty" (§4.1/§7-8).
const GHOSTTY_TERM_PROGRAM: &str = "ghostty";

/// Classify the session and derive its prefixed target — the sole place the
/// target-generation rule for hooks (§4.1/§2) is expressed. One of the three
/// supported terminals' targets when it can be derived, `process:<pid>`
/// otherwise:
///
/// - **iTerm2** (`iterm2:<UUID>`): only when **both** `$TERM_PROGRAM ==
///   "iTerm.app"` **and** `$ITERM_SESSION_ID` (shape `wNtNpN:UUID`) has a
///   UUID after its `:`. The target is the `:`-onward UUID half only, so the
///   reconcile gather (via AppleScript) lands on the same target —
///   AppleScript can't reproduce the `wNtNpN` prefix (§7-1).
///   `$ITERM_SESSION_ID` alone is not enough: apps launched from iTerm2
///   (e.g. VS Code's integrated terminal) inherit it while overwriting
///   `$TERM_PROGRAM`, so it would point at the launching tab (§7-1).
/// - **Terminal.app** (`apple-terminal:<tty path>`): `$TERM_PROGRAM ==
///   "Apple_Terminal"`; the tty is the ancestor walk's. `$TERM_SESSION_ID`
///   is not used (no AppleScript counterpart, §7-7).
/// - **Ghostty** (`ghostty:<tty path>`): `$TERM_PROGRAM == "ghostty"` **and**
///   `$TERM_PROGRAM_VERSION` at least `GHOSTTY_MIN_VERSION` (compared with
///   `parse_version_triple`); the tty is the ancestor walk's.
///   `$GHOSTTY_SURFACE_ID` is not used (it doesn't match AppleScript's `id`,
///   §7-8).
/// - Anything else (another or no `$TERM_PROGRAM`, iTerm.app without a usable
///   `$ITERM_SESSION_ID`, Ghostty with a missing, unparsable or too-old
///   version): `process:<pid>` with the walk's pid — tracked, but not
///   jumpable (§2/§8.66).
fn derive_target(env: &HookEnv, controlling: &ControllingProcess) -> String {
    match env.term_program.as_deref() {
        Some(ITERM_TERM_PROGRAM) => match iterm_uuid(env.iterm_session_id.as_deref()) {
            Some(uuid) => format!("iterm2:{uuid}"),
            None => process_target_for_pid(controlling.pid),
        },
        Some(APPLE_TERMINAL_TERM_PROGRAM) => format!("apple-terminal:{}", controlling.tty),
        Some(GHOSTTY_TERM_PROGRAM) if is_supported_ghostty(env.term_program_version.as_deref()) => {
            format!("ghostty:{}", controlling.tty)
        }
        _ => process_target_for_pid(controlling.pid),
    }
}

/// The non-empty UUID half (after the first `:`) of `$ITERM_SESSION_ID`.
fn iterm_uuid(iterm_session_id: Option<&str>) -> Option<&str> {
    iterm_session_id
        .and_then(|id| id.split_once(':'))
        .map(|(_position, uuid)| uuid)
        .filter(|uuid| !uuid.is_empty())
}

/// Whether `$TERM_PROGRAM_VERSION` names a Ghostty at or above
/// `GHOSTTY_MIN_VERSION`; a missing or unparsable version does not.
fn is_supported_ghostty(term_program_version: Option<&str>) -> bool {
    term_program_version
        .and_then(parse_version_triple)
        .is_some_and(|v| v >= GHOSTTY_MIN_VERSION)
}

fn str_field(raw: &Value, key: &str) -> Option<String> {
    raw.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn parse_enum_field<T: serde::de::DeserializeOwned>(
    raw: &Value,
    key: &str,
) -> Result<Option<T>, ExtractError> {
    match raw.get(key).and_then(|v| v.as_str()) {
        None => Ok(None),
        Some(s) => serde_json::from_value(Value::String(s.to_string()))
            .map(Some)
            .map_err(|e| ExtractError(format!("invalid {key}: {e}"))),
    }
}

fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Strip lightweight Markdown markup from `last_assistant_message` (§4.1):
/// the completion banner renders as raw text, so unstripped markup shows up
/// verbatim (for example `` All four links still return **`200`** — no
/// broken links ``).
///
/// Handled, content kept: backtick characters / `**` and `__` pairs / a
/// line-leading run of `#` followed by a space / `[text](url)` -> `text`.
/// Deliberately left alone: a solitary `*` or `_` (would misfire on
/// `snake_case` identifiers and file paths) and an unclosed `**`/`__` (no
/// closing pair to guess at, so it's left in place — §4.1: "leaving markup
/// behind is fine, breaking the text is not").
fn strip_markdown(s: &str) -> String {
    let no_backticks: String = s.chars().filter(|&c| c != '`').collect();
    let no_headings = strip_heading_markers(&no_backticks);
    let no_bold = strip_paired_delimiter(&no_headings, "**");
    let no_underline = strip_paired_delimiter(&no_bold, "__");
    strip_links(&no_underline)
}

/// Remove a line-leading heading marker (a run of `#` immediately followed
/// by a space) from every line, keeping any leading whitespace before the
/// `#` run and everything after the marker's space untouched.
fn strip_heading_markers(s: &str) -> String {
    s.split('\n')
        .map(strip_heading_marker_from_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_heading_marker_from_line(line: &str) -> String {
    let trimmed = line.trim_start();
    let leading_ws_len = line.len() - trimmed.len();
    let hash_len = trimmed.chars().take_while(|&c| c == '#').count();
    if hash_len == 0 {
        return line.to_string();
    }
    match trimmed[hash_len..].strip_prefix(' ') {
        Some(rest) => format!("{}{}", &line[..leading_ws_len], rest),
        // A `#` run with no following space isn't a heading marker (e.g. a
        // hashtag-like `#foo`) — leave the line untouched.
        None => line.to_string(),
    }
}

/// Remove matched pairs of `delim` (e.g. `**`), keeping the text between
/// each pair. An occurrence with no later matching `delim` is a solitary,
/// unclosed marker and is left untouched — along with everything after it,
/// since there's nothing left to pair it with.
fn strip_paired_delimiter(s: &str, delim: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let Some(open_idx) = rest.find(delim) else {
            result.push_str(rest);
            return result;
        };
        let after_open = &rest[open_idx + delim.len()..];
        let Some(close_idx) = after_open.find(delim) else {
            // No closing delimiter anywhere in the remainder: leave this
            // occurrence (and the rest of the string) as-is.
            result.push_str(rest);
            return result;
        };
        result.push_str(&rest[..open_idx]);
        result.push_str(&after_open[..close_idx]);
        rest = &after_open[close_idx + delim.len()..];
    }
}

/// Rewrite `[text](url)` to `text`. A `[` that isn't part of a well-formed
/// link (no matching `]`, or no `(url)` immediately after) is left in
/// place, and scanning resumes right after it.
fn strip_links(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let Some(open_idx) = rest.find('[') else {
            result.push_str(rest);
            return result;
        };
        let after_open = &rest[open_idx + 1..];
        let Some(text_end) = after_open.find(']') else {
            result.push_str(rest);
            return result;
        };
        let link_text = &after_open[..text_end];
        let after_text = &after_open[text_end + 1..];
        let Some(after_paren_open) = after_text.strip_prefix('(') else {
            // "[...]" not followed by "(": not a link. Keep the "[" and
            // resume scanning right after it.
            result.push_str(&rest[..open_idx + 1]);
            rest = after_open;
            continue;
        };
        let Some(url_end) = after_paren_open.find(')') else {
            result.push_str(&rest[..open_idx + 1]);
            rest = after_open;
            continue;
        };
        result.push_str(&rest[..open_idx]);
        result.push_str(link_text);
        rest = &after_paren_open[url_end + 1..];
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The controlling process the ancestor walk is assumed to have found
    /// (the `claude` process): pid 48213 on `/dev/ttys005`.
    fn claude() -> ControllingProcess {
        ControllingProcess { pid: 48213, tty: "/dev/ttys005".into() }
    }

    fn env(
        term_program: Option<&str>,
        term_program_version: Option<&str>,
        iterm_session_id: Option<&str>,
    ) -> HookEnv {
        HookEnv {
            term_program: term_program.map(str::to_string),
            term_program_version: term_program_version.map(str::to_string),
            iterm_session_id: iterm_session_id.map(str::to_string),
            claude_code_entrypoint: None,
        }
    }

    fn iterm_env() -> HookEnv {
        env(Some("iTerm.app"), None, Some("w0t0p0:UUID"))
    }

    /// The target `build_report` derives for `env` when the walk found `claude()`.
    fn target_for(env: HookEnv) -> String {
        let raw = json!({"session_id": "s1", "cwd": "/c"});
        build_report(HookEvent::SessionStart, &raw, &env, Some(&claude()), 100)
            .unwrap()
            .expect("a report with a controlling process must not be dropped")
            .target
            .expect("a report with a controlling process has a target")
    }

    // Target generation (§4.1/§2).

    #[test]
    fn iterm2_with_a_session_id_uses_the_uuid_half_as_target() {
        assert_eq!(target_for(iterm_env()), "iterm2:UUID");
    }

    #[test]
    fn iterm2_target_ignores_the_walked_tty() {
        // The iTerm2 key is the session UUID, never the tty (§2).
        assert_eq!(
            target_for(env(Some("iTerm.app"), Some("3.7.6"), Some("w0t0p0:UUID"))),
            "iterm2:UUID"
        );
    }

    #[test]
    fn iterm2_without_a_session_id_falls_back_to_the_process_target() {
        // §4.1: iTerm.app with no usable $ITERM_SESSION_ID is tracked by pid
        // instead of being dropped.
        assert_eq!(target_for(env(Some("iTerm.app"), None, None)), "process:48213");
    }

    #[test]
    fn iterm2_with_an_empty_session_id_falls_back_to_the_process_target() {
        assert_eq!(target_for(env(Some("iTerm.app"), None, Some(""))), "process:48213");
    }

    #[test]
    fn iterm2_with_a_session_id_without_a_colon_falls_back_to_the_process_target() {
        // Not the documented wNtNpN:UUID shape (§7-1): no UUID half to use.
        assert_eq!(
            target_for(env(Some("iTerm.app"), None, Some("no-colon-here"))),
            "process:48213"
        );
    }

    #[test]
    fn iterm2_with_an_empty_uuid_half_falls_back_to_the_process_target() {
        assert_eq!(target_for(env(Some("iTerm.app"), None, Some("w0t0p0:"))), "process:48213");
    }

    #[test]
    fn inherited_iterm_session_id_under_vscode_is_not_an_iterm2_target() {
        // §4.1/§7-1: VS Code's integrated terminal, launched from an iTerm2
        // tab, inherits that tab's $ITERM_SESSION_ID but overwrites
        // $TERM_PROGRAM — it must not be classified as the iTerm2 tab.
        assert_eq!(
            target_for(env(Some("vscode"), Some("1.100.0"), Some("w0t0p0:UUID"))),
            "process:48213"
        );
    }

    #[test]
    fn inherited_iterm_session_id_without_term_program_is_not_an_iterm2_target() {
        assert_eq!(target_for(env(None, None, Some("w0t0p0:UUID"))), "process:48213");
    }

    #[test]
    fn apple_terminal_uses_the_walked_tty_as_target() {
        assert_eq!(
            target_for(env(Some("Apple_Terminal"), Some("455"), None)),
            "apple-terminal:/dev/ttys005"
        );
    }

    #[test]
    fn ghostty_at_or_above_the_minimum_version_uses_the_walked_tty_as_target() {
        for version in ["1.4.0", "1.4.1", "1.10.0", "2.0.0"] {
            assert_eq!(
                target_for(env(Some("ghostty"), Some(version), None)),
                "ghostty:/dev/ttys005",
                "version {version}"
            );
        }
    }

    #[test]
    fn ghostty_non_release_builds_compare_only_the_part_before_dash_or_plus() {
        // §4.1/§7-8: non-release builds report `X.Y.Z-<branch>+<short hash>`.
        for (version, expected) in [
            ("1.4.0-main+abc1234", "ghostty:/dev/ttys005"),
            ("1.4.0-dev+0000000", "ghostty:/dev/ttys005"),
            ("1.4.0+abc1234", "ghostty:/dev/ttys005"),
            ("1.3.1-main+abc1234", "process:48213"),
        ] {
            assert_eq!(target_for(env(Some("ghostty"), Some(version), None)), expected, "version {version}");
        }
    }

    #[test]
    fn ghostty_below_the_minimum_version_falls_back_to_the_process_target() {
        // §7-8: Ghostty 1.3.x has no `tty` on its AppleScript `terminal`.
        for version in ["1.3.0", "1.3.1", "0.9.9"] {
            assert_eq!(
                target_for(env(Some("ghostty"), Some(version), None)),
                "process:48213",
                "version {version}"
            );
        }
    }

    #[test]
    fn ghostty_without_a_version_falls_back_to_the_process_target() {
        assert_eq!(target_for(env(Some("ghostty"), None, None)), "process:48213");
    }

    #[test]
    fn ghostty_with_an_unparsable_version_falls_back_to_the_process_target() {
        for version in ["", "tip", "1.4", "1.4.0.1", "v1.4.0", "1.x.0", "1..0", " 1.4.0"] {
            assert_eq!(
                target_for(env(Some("ghostty"), Some(version), None)),
                "process:48213",
                "version {version:?}"
            );
        }
    }

    #[test]
    fn other_or_missing_term_program_falls_back_to_the_process_target() {
        for term_program in [Some("vscode"), Some("WezTerm"), Some("some-future-terminal"), Some(""), None] {
            assert_eq!(
                target_for(env(term_program, None, None)),
                "process:48213",
                "TERM_PROGRAM {term_program:?}"
            );
        }
    }

    #[test]
    fn every_report_carries_the_walked_pid_whatever_the_target() {
        // §4.1/§4.2: the pid is sent regardless of the target kind.
        let raw = json!({"session_id": "s1", "cwd": "/c"});
        for env in [
            iterm_env(),
            env(Some("Apple_Terminal"), None, None),
            env(Some("ghostty"), Some("1.4.0"), None),
            env(Some("ghostty"), Some("1.3.1"), None),
            env(Some("vscode"), None, None),
            env(None, None, None),
        ] {
            let r = build_report(HookEvent::Stop, &raw, &env, Some(&claude()), 1)
                .unwrap()
                .expect("not dropped");
            assert_eq!(r.pid, Some(48213), "env {env:?}");
        }
    }

    /// Every environment the target classification distinguishes, for the
    /// cases where the ancestor walk found no controlling terminal.
    fn every_term_program_env() -> [HookEnv; 7] {
        [
            iterm_env(),
            env(Some("iTerm.app"), None, None),
            env(Some("Apple_Terminal"), Some("455"), None),
            env(Some("ghostty"), Some("1.4.0"), None),
            env(Some("ghostty"), Some("1.3.1"), None),
            env(Some("vscode"), None, None),
            env(None, None, None),
        ]
    }

    const EVENTS_OTHER_THAN_SESSION_END: [HookEvent; 6] = [
        HookEvent::SessionStart,
        HookEvent::UserPromptSubmit,
        HookEvent::PostToolUse,
        HookEvent::PostToolUseFailure,
        HookEvent::Notification,
        HookEvent::Stop,
    ];

    #[test]
    fn no_controlling_process_drops_every_event_but_session_end_for_every_term_program() {
        // §4.1/§8.66: a session with no terminal anywhere up the walk is not
        // tracked, whichever terminal the environment claims.
        let raw = json!({"session_id": "s1", "cwd": "/c", "prompt": "p", "background_tasks": []});
        for env in every_term_program_env() {
            for event in EVENTS_OTHER_THAN_SESSION_END {
                let r = build_report(event, &raw, &env, None, 1).unwrap();
                assert_eq!(r, None, "event {event:?}, env {env:?}");
            }
        }
    }

    #[test]
    fn no_controlling_process_still_sends_session_end_without_target_or_pid_for_every_term_program() {
        // A closed terminal window detaches the claude process from its
        // terminal before its SessionEnd hook runs, so the walk finds
        // nothing; the SessionEnd is still sent so the daemon can remove the
        // entry by session_id (§4.2). The environment (iTerm2 variables
        // included) is not used to invent a target.
        let raw = json!({
            "session_id": "s1",
            "cwd": "/c",
            "transcript_path": "/c/t.jsonl",
            "reason": "other"
        });
        for env in every_term_program_env() {
            let r = build_report(HookEvent::SessionEnd, &raw, &env, None, 7)
                .unwrap()
                .unwrap_or_else(|| panic!("SessionEnd must not be dropped, env {env:?}"));
            assert_eq!(
                r,
                ReportPayload {
                    event: HookEvent::SessionEnd,
                    target: None,
                    session_id: "s1".into(),
                    cwd: "/c".into(),
                    transcript_path: Some("/c/t.jsonl".into()),
                    ts: 7,
                    source: None,
                    notification_type: None,
                    message: None,
                    prompt: None,
                    background_tasks: None,
                    last_assistant_message: None,
                    pid: None,
                },
                "env {env:?}"
            );
        }
    }

    #[test]
    fn targetless_session_end_still_requires_a_session_id() {
        // Without a session_id the daemon could not match the entry.
        let raw = json!({"cwd": "/c"});
        assert!(build_report(HookEvent::SessionEnd, &raw, &iterm_env(), None, 1).is_err());
    }

    #[test]
    fn session_end_with_a_controlling_process_keeps_its_target_and_pid() {
        let raw = json!({"session_id": "s1", "cwd": "/c"});
        let r = build_report(HookEvent::SessionEnd, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.target.as_deref(), Some("iterm2:UUID"));
        assert_eq!(r.pid, Some(48213));
    }

    #[test]
    fn truncates_prompt_to_80_chars_by_char_not_byte() {
        // multi-byte chars: naive byte-slicing at 80 could split a codepoint.
        let long_prompt: String = "€".repeat(100);
        let raw = json!({"session_id": "s1", "cwd": "/c", "prompt": long_prompt});
        let r = build_report(HookEvent::UserPromptSubmit, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.prompt.unwrap().chars().count(), 80);
    }

    #[test]
    fn task_notification_prompt_is_omitted_from_the_payload() {
        // §3.6: a background-agent completion wake-up must not overwrite
        // `task`; the extraction drops the prompt so the daemon's
        // prompt-carrying rule leaves the previous task alone.
        let raw = json!({
            "session_id": "s1",
            "cwd": "/c",
            "prompt": "<task-notification>Background agent finished: build the docs"
        });
        let r = build_report(HookEvent::UserPromptSubmit, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.prompt, None, "task-notification prompt must be omitted");
        assert_eq!(r.event, HookEvent::UserPromptSubmit, "the event itself still goes through");
    }

    #[test]
    fn ordinary_prompt_is_still_carried() {
        let raw = json!({"session_id": "s1", "cwd": "/c", "prompt": "implement the thing"});
        let r = build_report(HookEvent::UserPromptSubmit, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.prompt.as_deref(), Some("implement the thing"));
    }

    #[test]
    fn task_notification_prefix_must_be_at_the_start_to_count() {
        // A user prompt that merely mentions the tag mid-text is a real
        // request and must keep its prompt.
        let raw = json!({"session_id": "s1", "cwd": "/c",
            "prompt": "explain what <task-notification> means"});
        let r = build_report(HookEvent::UserPromptSubmit, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert!(r.prompt.is_some());
    }

    #[test]
    fn missing_session_id_is_an_error() {
        let raw = json!({"cwd": "/c"});
        assert!(build_report(HookEvent::SessionStart, &raw, &iterm_env(), Some(&claude()), 1).is_err());
    }

    #[test]
    fn unknown_notification_type_becomes_unknown_variant() {
        let raw = json!({"session_id": "s1", "cwd": "/c", "notification_type": "totally_new"});
        let r = build_report(HookEvent::Notification, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.notification_type, Some(NotificationType::Unknown));
    }

    #[test]
    fn background_tasks_array_is_passed_through_opaquely() {
        let raw = json!({"session_id": "s1", "cwd": "/c", "background_tasks": [{"id":"1","status":"running"}]});
        let r = build_report(HookEvent::Stop, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.background_tasks.unwrap().len(), 1);
    }

    #[test]
    fn missing_background_tasks_is_none() {
        let raw = json!({"session_id": "s1", "cwd": "/c"});
        let r = build_report(HookEvent::Stop, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.background_tasks, None);
    }

    #[test]
    fn last_assistant_message_is_extracted_and_truncated_to_200_chars_by_char_not_byte() {
        // multi-byte chars: naive byte-slicing at 200 could split a codepoint
        // (same care as the 80-char prompt truncation above).
        let long_message: String = "€".repeat(300);
        let raw = json!({"session_id": "s1", "cwd": "/c", "last_assistant_message": long_message});
        let r = build_report(HookEvent::Stop, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.last_assistant_message.unwrap().chars().count(), 200);
    }

    #[test]
    fn missing_last_assistant_message_is_none() {
        let raw = json!({"session_id": "s1", "cwd": "/c"});
        let r = build_report(HookEvent::Stop, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.last_assistant_message, None);
    }

    /// Real captured payload (fixtures/stop_no_background_tasks.json, §7-3):
    /// the extraction must pull `last_assistant_message` out and pass it
    /// through unchanged (it's well under the 200-char cap).
    #[test]
    fn extracts_last_assistant_message_from_the_real_stop_fixture() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/stop_no_background_tasks.json");
        let contents = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read fixture {}: {e}", path.display()));
        let raw: Value = serde_json::from_str(&contents).unwrap();
        let r = build_report(HookEvent::Stop, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            r.last_assistant_message.as_deref(),
            Some(
                "Here is the project root listing:\n\nCLAUDE.md\nCargo.lock\nCargo.toml\napp\ncrates\ndocs\nfixtures\nhooks\nrust-toolchain.toml\nscripts\ntarget\n\nLet me know if you want the contents of any subdirectory."
            )
        );
        assert_eq!(r.background_tasks.as_ref().map(|v| v.is_empty()), Some(true));
    }

    // strip_markdown (§4.1) — pure-function unit tests.

    #[test]
    fn strip_markdown_removes_backticks_and_bold_around_the_observed_example() {
        // The banner renders raw text, so `**` and backticks would show
        // through verbatim (§4.1).
        let input = "All four links still return **`200`** — no broken links";
        assert_eq!(
            strip_markdown(input),
            "All four links still return 200 — no broken links"
        );
    }

    #[test]
    fn strip_markdown_removes_heading_markers_across_multiple_lines() {
        let input = "# Summary\n\n## Details\nEverything passed.\n### Nested ### still trimmed only at line start";
        assert_eq!(
            strip_markdown(input),
            "Summary\n\nDetails\nEverything passed.\nNested ### still trimmed only at line start"
        );
    }

    #[test]
    fn strip_markdown_rewrites_markdown_links_to_their_text() {
        let input = "See [the docs](https://example.invalid/docs) for details.";
        assert_eq!(strip_markdown(input), "See the docs for details.");
    }

    #[test]
    fn strip_markdown_leaves_an_unclosed_bold_marker_untouched() {
        // §4.1: a solitary, unclosed `**`/`__` is left as-is rather than guessed at.
        let input = "Started **bold but never closed";
        assert_eq!(strip_markdown(input), input);
    }

    #[test]
    fn strip_markdown_does_not_touch_solitary_asterisks_or_underscores() {
        // §4.1: single `*`/`_` must survive untouched — snake_case identifiers,
        // paths, and single-star emphasis are not markup this function handles.
        let input = "Renamed foo_bar_baz.rs and passed *args through the call";
        assert_eq!(strip_markdown(input), input);
    }

    #[test]
    fn strip_markdown_leaves_ordinary_text_with_no_markup_unchanged() {
        let input = "Done. All 54 tests pass.";
        assert_eq!(strip_markdown(input), input);
    }

    #[test]
    fn last_assistant_message_markdown_is_stripped_before_the_200_char_truncation() {
        // Build a message that is over the 200-char cap *with* its markup but
        // exactly 200 chars once the `**` pair is stripped. If truncation ran
        // first, the closing `**` would be cut off, leaving a stray, now-unclosed
        // `**` prefix behind and only 198 of the 200 inner characters.
        let raw_message = format!("**{}**", "a".repeat(200));
        let raw = json!({"session_id": "s1", "cwd": "/c", "last_assistant_message": raw_message});
        let r = build_report(HookEvent::Stop, &raw, &iterm_env(), Some(&claude()), 1)
            .unwrap()
            .unwrap();
        assert_eq!(r.last_assistant_message.as_deref(), Some("a".repeat(200).as_str()));
    }

    // decide (§4.1): the order of the daemon's decisions on a hook request.

    fn hook(event: HookEvent, env: HookEnv, walk: Option<(u32, &str)>) -> HookRequest {
        HookRequest {
            event,
            payload: json!({"session_id": "s1", "cwd": "/c", "transcript_path": "/c/t.jsonl"}),
            env,
            pid: walk.map(|(pid, _)| pid),
            tty: walk.map(|(_, tty)| tty.to_string()),
            ts: 9,
        }
    }

    fn sdk_cli(base: HookEnv) -> HookEnv {
        HookEnv { claude_code_entrypoint: Some("sdk-cli".into()), ..base }
    }

    const ALL_EVENTS: [HookEvent; 7] = [
        HookEvent::SessionStart,
        HookEvent::UserPromptSubmit,
        HookEvent::PostToolUse,
        HookEvent::PostToolUseFailure,
        HookEvent::Notification,
        HookEvent::Stop,
        HookEvent::SessionEnd,
    ];

    #[test]
    fn a_non_interactive_session_is_ignored_for_every_event_with_or_without_a_walk_result() {
        // §4.1/§8.67: SessionEnd included, since no entry was ever registered.
        for event in ALL_EVENTS {
            for walk in [Some((48213, "/dev/ttys005")), None] {
                for base in [iterm_env(), HookEnv::default()] {
                    let d = decide(&hook(event, sdk_cli(base.clone()), walk));
                    assert_eq!(d, HookDecision::NonInteractive, "{event:?} walk {walk:?} env {base:?}");
                }
            }
        }
    }

    #[test]
    fn other_entrypoint_values_go_on_to_the_usual_decision() {
        for value in [None, Some(""), Some("cli"), Some("claude-vscode"), Some("some-future-entrypoint")] {
            let env = HookEnv { claude_code_entrypoint: value.map(str::to_string), ..iterm_env() };
            let HookDecision::Apply(r) = decide(&hook(HookEvent::Stop, env, Some((48213, "/dev/ttys005")))) else {
                panic!("entrypoint {value:?} must be applied");
            };
            assert_eq!(r.target.as_deref(), Some("iterm2:UUID"), "entrypoint {value:?}");
        }
    }

    #[test]
    fn without_a_walk_result_only_session_end_is_applied_and_without_a_target() {
        for event in ALL_EVENTS {
            let d = decide(&hook(event, iterm_env(), None));
            if event == HookEvent::SessionEnd {
                let HookDecision::Apply(r) = d else { panic!("SessionEnd must be applied, got {d:?}") };
                assert_eq!((r.target, r.pid), (None, None));
                assert_eq!(r.session_id, "s1");
            } else {
                assert_eq!(d, HookDecision::NoTerminal, "{event:?}");
            }
        }
    }

    #[test]
    fn half_a_walk_result_counts_as_none() {
        // The walk yields the pid and tty together; a request with only one
        // of them (or an empty tty) is treated as "no controlling process".
        for (pid, tty) in [(Some(48213), None), (None, Some("/dev/ttys005")), (Some(48213), Some(""))] {
            let mut h = hook(HookEvent::Stop, iterm_env(), None);
            h.pid = pid;
            h.tty = tty.map(str::to_string);
            assert_eq!(decide(&h), HookDecision::NoTerminal, "pid {pid:?} tty {tty:?}");
        }
    }

    #[test]
    fn a_walk_result_is_classified_and_carries_its_pid_and_the_hook_ts() {
        let d = decide(&hook(
            HookEvent::SessionStart,
            env(Some("Apple_Terminal"), None, None),
            Some((48213, "/dev/ttys005")),
        ));
        let HookDecision::Apply(r) = d else { panic!("expected Apply, got {d:?}") };
        assert_eq!(r.target.as_deref(), Some("apple-terminal:/dev/ttys005"));
        assert_eq!(r.pid, Some(48213));
        assert_eq!(r.ts, 9);
        assert_eq!(r.transcript_path.as_deref(), Some("/c/t.jsonl"));
    }

    #[test]
    fn a_payload_without_session_id_or_cwd_is_invalid() {
        for payload in [json!({"cwd": "/c"}), json!({"session_id": "s1"}), json!("not an object"), json!(null)] {
            let mut h = hook(HookEvent::Stop, iterm_env(), Some((48213, "/dev/ttys005")));
            h.payload = payload.clone();
            assert!(matches!(decide(&h), HookDecision::Invalid(_)), "payload {payload}");
        }
    }
}
