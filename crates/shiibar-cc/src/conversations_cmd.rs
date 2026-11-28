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

use crate::daemon::{self, Failure};
use crate::exitcode;
use serde::Serialize;
use shiibar_cc_client::ClientError;
use shiibar_cc_proto::{
    ConversationDetail, ConversationSummary, ConversationsSearchResponse, ConversationsShowResponse, IndexEvent,
    QUERY_TOO_SHORT_ERROR, Request,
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
