//! `shiibar-cc conversations index|search|show` (DESIGN.md §4.4): send the
//! `conversations_index` / `conversations_search` / `conversations_show`
//! request (§4.2) and print the answer. Output is dual, like doctor: default
//! human-readable text, `--json` machine-readable — and the JSON shapes are
//! the PUBLIC contract scripts may depend on (snake_case, epoch seconds,
//! consumers ignore unknown fields).
//!
//! Exit codes (§4.4): `index`/`search` 0 or 1 (0 matches is still 0; a query
//! with no valid term is 1, never a silent empty result); `show` 0 / 1 / 2
//! (2 = session id not in the index). No daemon is exit 1.
//!
//! `star` / `unstar` / `archive` / `unarchive` send the mark requests, and
//! `starred` / `archived` print the lists the daemon keeps (§4.2): a
//! `not_found` refusal is exit 2, `archived` and `live` are exit 1.

use crate::daemon::{self, Failure};
use crate::exitcode;
use serde::Serialize;
use shiibar_cc_client::ClientError;
use shiibar_cc_proto::{
    AckResponse, ConversationDetail, ConversationSummary, ConversationsSearchResponse, ConversationsShowResponse,
    IndexEvent, MARK_ARCHIVED, MARK_LIVE, MARK_NOT_FOUND, MarksResponse, QUERY_TOO_SHORT_ERROR, Request, StarEdge,
    StarPosition,
};
use std::io::Write;
use std::path::Path;

/// §4.4: `{"conversations":[{"session_id","cwd","title","updated_at","live","last_prompt"}]}`.
#[derive(Serialize)]
struct SearchJson<'a> {
    conversations: &'a [ConversationSummary],
}

fn print_failure(err: &mut dyn Write, failure: Failure) -> i32 {
    let _ = writeln!(err, "{}", failure.message);
    failure.exit_code
}

/// `conversations index [--json]`: the daemon's event stream, printed line
/// by line as it arrives with `--json`.
pub fn run_index(socket_path: &Path, json: bool, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    const PREFIX: &str = "shiibar-cc conversations index";
    let lines = match shiibar_cc_client::connection::request_lines(socket_path, &Request::ConversationsIndex) {
        Ok(lines) => lines,
        Err(e) => return print_failure(err, daemon::failure(PREFIX, e)),
    };
    for line in lines {
        let line = match line {
            Ok(line) => line,
            Err(e) => return print_failure(err, daemon::failure(PREFIX, e)),
        };
        let event = match serde_json::from_str::<IndexEvent>(&line) {
            Ok(event) => event,
            // Not an event: the daemon rejected the request.
            Err(_) => return print_failure(err, daemon::failure(PREFIX, rejection(&line))),
        };
        if json {
            let _ = writeln!(out, "{line}");
            let _ = out.flush(); // line stream: consumers draw the latest line
        }
        match event {
            IndexEvent::Done { indexed, removed } => {
                if !json {
                    let _ = writeln!(out, "Indexed {indexed} conversation(s), removed {removed}.");
                }
                return exitcode::OK;
            }
            IndexEvent::Error { message } => {
                let _ = writeln!(err, "{PREFIX}: {message}");
                return exitcode::ERROR;
            }
            IndexEvent::Start { .. } | IndexEvent::Progress { .. } => {}
        }
    }
    let _ = writeln!(err, "{PREFIX}: shiibar-ccd closed the stream before the build finished");
    exitcode::ERROR
}

/// The error of a line that is not an index event: the daemon's
/// `{"ok":false,"error":...}`, or an unreadable line.
fn rejection(line: &str) -> ClientError {
    let value: Option<serde_json::Value> = serde_json::from_str(line).ok();
    match value
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(serde_json::Value::as_str)
    {
        Some(error) => ClientError::Daemon(error.to_string()),
        None => ClientError::Protocol(format!("invalid response from shiibar-ccd: {line}")),
    }
}

/// `conversations search [<query>] [--json]`.
pub fn run_search(
    socket_path: &Path,
    query: Option<&str>,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let req = Request::ConversationsSearch {
        query: query.unwrap_or("").to_string(),
    };
    let rows = match shiibar_cc_client::connection::request::<ConversationsSearchResponse>(socket_path, &req) {
        Ok(resp) => resp.conversations,
        // The user's input, printed as it is (§4.4).
        Err(ClientError::Daemon(message)) if message == QUERY_TOO_SHORT_ERROR => {
            let _ = writeln!(err, "{message}");
            return exitcode::ERROR;
        }
        Err(e) => return print_failure(err, daemon::failure("shiibar-cc conversations search", e)),
    };
    if json {
        if let Ok(s) = serde_json::to_string(&SearchJson { conversations: &rows }) {
            let _ = writeln!(out, "{s}");
        }
    } else {
        let _ = writeln!(out, "{}", format_search_table(&rows, now_epoch_secs()));
    }
    exitcode::OK
}

/// `conversations show <session-id> [--json]`.
pub fn run_show(socket_path: &Path, session_id: &str, json: bool, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let req = Request::ConversationsShow {
        session_id: session_id.to_string(),
    };
    let result = match daemon::request::<ConversationsShowResponse>(socket_path, &req, "shiibar-cc conversations show")
    {
        Ok(ConversationsShowResponse {
            conversation: Some(c), ..
        }) => c,
        Ok(ConversationsShowResponse { conversation: None, .. }) => {
            let _ = writeln!(err, "no conversation with session id '{session_id}' in the index");
            return exitcode::NOT_FOUND;
        }
        Err(f) => return print_failure(err, f),
    };
    if json {
        // §4.4: `{"session_id","cwd","title","updated_at","messages":[{"seq","role","text"}]}`.
        if let Ok(s) = serde_json::to_string::<ConversationDetail>(&result) {
            let _ = writeln!(out, "{s}");
        }
    } else {
        let _ = writeln!(out, "session: {}", result.session_id);
        let _ = writeln!(out, "cwd: {}", result.cwd.as_deref().unwrap_or("-"));
        let _ = writeln!(out, "title: {}", result.title.as_deref().unwrap_or("-"));
        for m in &result.messages {
            let _ = writeln!(out, "\n[{}]\n{}", m.role, m.text);
        }
    }
    exitcode::OK
}

/// The parsed arguments of `conversations star`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarArgs {
    pub session_id: String,
    pub position: StarPosition,
}

/// Parse `star <session-id> [--top|--bottom|--before <session-id>]`
/// (the arguments after `star`). The default position is `--bottom`. `Err`
/// is a usage error.
pub fn parse_star_args(args: &[String]) -> Result<StarArgs, String> {
    const USAGE: &str = "usage: shiibar-cc conversations star <session-id> [--top|--bottom|--before <session-id>]";
    let mut session_id: Option<String> = None;
    let mut position: Option<StarPosition> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let next_position = match arg.as_str() {
            "--top" => StarPosition::Edge(StarEdge::Top),
            "--bottom" => StarPosition::Edge(StarEdge::Bottom),
            "--before" => match iter.next() {
                Some(before) if !before.starts_with("--") => StarPosition::Before { before: before.clone() },
                _ => return Err(USAGE.to_string()),
            },
            flag if flag.starts_with("--") => return Err(USAGE.to_string()),
            id => {
                if session_id.replace(id.to_string()).is_some() {
                    return Err(USAGE.to_string());
                }
                continue;
            }
        };
        if position.replace(next_position).is_some() {
            return Err(USAGE.to_string());
        }
    }
    match session_id {
        Some(session_id) => Ok(StarArgs {
            session_id,
            position: position.unwrap_or(StarPosition::Edge(StarEdge::Bottom)),
        }),
        None => Err(USAGE.to_string()),
    }
}

/// The mark requests sent by `star` / `unstar` / `archive` / `unarchive`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkCommand {
    Star(StarArgs),
    Unstar(String),
    Archive(String),
    Unarchive(String),
}

/// Send one mark request (§4.2) and turn a refusal into its exit code and
/// stderr line (§4.4). Prints nothing on success.
pub fn run_mark(socket_path: &Path, command: &MarkCommand, err: &mut dyn Write) -> i32 {
    let (verb, session_id, req) = match command {
        MarkCommand::Star(args) => (
            "star",
            &args.session_id,
            Request::Star {
                session_id: args.session_id.clone(),
                position: Some(args.position.clone()),
            },
        ),
        MarkCommand::Unstar(id) => ("unstar", id, Request::Unstar { session_id: id.clone() }),
        MarkCommand::Archive(id) => ("archive", id, Request::Archive { session_id: id.clone() }),
        MarkCommand::Unarchive(id) => ("unarchive", id, Request::Unarchive { session_id: id.clone() }),
    };
    let prefix = format!("shiibar-cc conversations {verb}");
    match shiibar_cc_client::connection::request::<AckResponse>(socket_path, &req) {
        Ok(_) => exitcode::OK,
        Err(ClientError::Daemon(reason)) if reason == MARK_NOT_FOUND => {
            let message = match command {
                MarkCommand::Star(StarArgs {
                    position: StarPosition::Before { before },
                    ..
                }) => format!("no conversation with session id '{session_id}' in the index, or '{before}' is not starred"),
                _ => format!("no conversation with session id '{session_id}' in the index"),
            };
            let _ = writeln!(err, "{prefix}: {message}");
            exitcode::NOT_FOUND
        }
        Err(ClientError::Daemon(reason)) if reason == MARK_ARCHIVED => {
            let _ = writeln!(err, "{prefix}: the conversation is archived; unarchive it first");
            exitcode::ERROR
        }
        Err(ClientError::Daemon(reason)) if reason == MARK_LIVE => {
            let _ = writeln!(err, "{prefix}: the conversation is running and can't be archived");
            exitcode::ERROR
        }
        Err(e) => print_failure(err, daemon::failure(&prefix, e)),
    }
}

/// Which list `starred` / `archived` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkList {
    Starred,
    Archived,
}

/// `conversations starred [--json]` / `conversations archived [--json]`:
/// the list's conversations in its order, in the shapes of `search`.
/// Session ids not in the index are left out.
pub fn run_list_marks(
    socket_path: &Path,
    list: MarkList,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let prefix = match list {
        MarkList::Starred => "shiibar-cc conversations starred",
        MarkList::Archived => "shiibar-cc conversations archived",
    };
    // The search first: its catch-up drops the marks of conversations that
    // left the index, so the lists read next match the conversations.
    let browse = Request::ConversationsSearch { query: String::new() };
    let rows = match daemon::request::<ConversationsSearchResponse>(socket_path, &browse, prefix) {
        Ok(resp) => resp.conversations,
        Err(f) => return print_failure(err, f),
    };
    let marks = match daemon::request::<MarksResponse>(socket_path, &Request::Marks, prefix) {
        Ok(resp) => resp.marks,
        Err(f) => return print_failure(err, f),
    };
    let ids = match list {
        MarkList::Starred => &marks.starred,
        MarkList::Archived => &marks.archived,
    };
    let listed = select_in_order(&rows, ids);
    if json {
        if let Ok(s) = serde_json::to_string(&SearchJson { conversations: &listed }) {
            let _ = writeln!(out, "{s}");
        }
    } else {
        let _ = writeln!(out, "{}", format_search_table(&listed, now_epoch_secs()));
    }
    exitcode::OK
}

/// The conversations of `rows` whose session ids are in `ids`, in the order
/// of `ids`.
fn select_in_order(rows: &[ConversationSummary], ids: &[String]) -> Vec<ConversationSummary> {
    ids.iter()
        .filter_map(|id| rows.iter().find(|r| &r.session_id == id).cloned())
        .collect()
}

fn now_epoch_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Human-facing table (not a contract): age, running marker, folder label,
/// session id, title.
fn format_search_table(rows: &[ConversationSummary], now: i64) -> String {
    if rows.is_empty() {
        return "(no conversations)".to_string();
    }
    let cells: Vec<(String, &str, String, &str, &str)> = rows
        .iter()
        .map(|r| {
            (
                crate::list_cmd::format_elapsed(now - r.updated_at),
                if r.live { "running" } else { "" },
                shiibar_cc_client::label::format_cwd_label(r.cwd.as_deref().unwrap_or("")),
                r.session_id.as_str(),
                r.title.as_deref().unwrap_or("-"),
            )
        })
        .collect();
    let age_w = cells.iter().map(|c| c.0.len()).max().unwrap_or(0);
    let label_w = cells.iter().map(|c| c.2.len()).max().unwrap_or(0);
    cells
        .iter()
        .map(|(age, run, label, id, title)| format!("{age:>age_w$}  {run:<7}  {label:<label_w$}  {id}  {title}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn star_args_default_to_the_bottom() {
        assert_eq!(
            parse_star_args(&args(&["s1"])),
            Ok(StarArgs { session_id: "s1".into(), position: StarPosition::Edge(StarEdge::Bottom) })
        );
        assert_eq!(
            parse_star_args(&args(&["--top", "s1"])),
            Ok(StarArgs { session_id: "s1".into(), position: StarPosition::Edge(StarEdge::Top) })
        );
        assert_eq!(
            parse_star_args(&args(&["s1", "--before", "s2"])),
            Ok(StarArgs { session_id: "s1".into(), position: StarPosition::Before { before: "s2".into() } })
        );
    }

    #[test]
    fn star_args_reject_two_positions_two_ids_and_a_missing_value() {
        for bad in [
            &["s1", "--top", "--bottom"][..],
            &["s1", "s2"],
            &["s1", "--before"],
            &["s1", "--before", "--top"],
            &["--top"],
            &["s1", "--json"],
        ] {
            assert!(parse_star_args(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn select_in_order_follows_the_list_and_skips_unindexed_ids() {
        let row = |id: &str| ConversationSummary {
            session_id: id.into(),
            cwd: None,
            title: None,
            updated_at: 0,
            live: false,
            last_prompt: None,
        };
        let rows = [row("a"), row("b"), row("c")];
        let picked = select_in_order(&rows, &args(&["c", "gone", "a"]));
        let ids: Vec<&str> = picked.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, ["c", "a"]);
    }
}
