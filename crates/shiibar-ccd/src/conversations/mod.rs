//! Conversations: index, search and read Claude Code transcripts
//! (DESIGN.md §4.6). ALL knowledge of the transcript files, the
//! `~/.claude/sessions` pid registry, and SQLite lives inside this module
//! (design principle 2 — the same localization as the terminal knowledge in
//! the terminal modules). `service` runs these operations for the daemon's
//! requests; the functions here never touch the daemon's state.
//!
//! Invariant (§4.6): every operation answers against the CURRENT state of
//! the transcripts. The DB is a self-updating internal cache — `index` and
//! `search` run the catch-up first (under the `<DB path>.lock` flock);
//! `show` only reads the DB (whatever the list showed is indexed).

pub mod db;
pub mod excerpt;
pub mod live;
pub mod lock;
pub mod service;
pub mod transcript;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Everything the environment injects (M34 brief): the transcript root,
/// the pid-file registry, the DB path, the process liveness check, and the
/// home directory of the folder labels. Tests substitute all of them; the
/// daemon's `main.rs` wires the real ones.
pub struct Deps {
    /// Default `~/.claude/projects`.
    pub projects_dir: PathBuf,
    /// Default `~/.claude/sessions`.
    pub sessions_dir: PathBuf,
    /// Default `resolve_state_dir()/conversations-index.db` (§9).
    pub db_path: PathBuf,
    pub probe: Box<dyn live::LivenessProbe>,
    /// `$HOME`, for the folder label the search matches (§4.5 "display
    /// label", §4.6 "search"); None = no home-relative labels.
    pub home_dir: Option<String>,
}

/// Progress stream for `index` (§4.4: start / progress / done; the error
/// event is added by `service`, which turns a failed build into it). `start` can appear more
/// than once in a stream and counters are non-monotonic (builder handover
/// while relaying) — consumers always draw the latest line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressEvent {
    /// `full_build`: this build is a full build (first build, schema
    /// version rebuild, corruption recovery) rather than an incremental
    /// catch-up (§4.4).
    Start {
        total: u64,
        full_build: bool,
    },
    Progress {
        done: u64,
        total: u64,
    },
    Done {
        indexed: u64,
        removed: u64,
    },
}

/// Emission throttle for progress events: every N files or every interval
/// (§9: "100 files or 250ms").
const PROGRESS_EMIT_FILES: u64 = 100;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(250);

/// Poll cadence while relaying another builder's progress (M34 brief:
/// about 250ms).
const RELAY_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// One indexed conversation as the starred and archived lists need it
/// after a catch-up (§4.6): whether it is in the index, and its live flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedSession {
    pub session_id: String,
    pub live: bool,
}

/// `conversations index`: catch-up only (§4.4/§4.6).
pub fn run_index(deps: &Deps, emit: &mut dyn FnMut(ProgressEvent)) -> anyhow::Result<()> {
    run_index_with_sessions(deps, emit).map(|_| ())
}

/// `run_index`, also returning every indexed conversation after the
/// catch-up (newest first).
pub fn run_index_with_sessions(
    deps: &Deps,
    emit: &mut dyn FnMut(ProgressEvent),
) -> anyhow::Result<Vec<IndexedSession>> {
    ensure_state_dir(&deps.db_path)?;
    let lock_path = lock::lock_path_for(&deps.db_path);
    let _lock = match lock::try_acquire(&lock_path)? {
        Some(l) => l,
        None => wait_relaying_progress(&lock_path, &deps.db_path, emit)?,
    };
    let (mut db, full_build) = db::open_rw(&deps.db_path)?;
    let outcome = catch_up(deps, &mut db, full_build, emit)?;
    let sessions = indexed_sessions(&db)?;
    emit(ProgressEvent::Done {
        indexed: outcome.indexed,
        removed: outcome.removed,
    });
    Ok(sessions)
}

/// The catch-up `conversations_search` runs (waiting for a running build),
/// without a query: what the mark requests run before they judge a session
/// id (§4.2). Returns every indexed conversation, newest first.
pub fn run_catch_up(deps: &Deps) -> anyhow::Result<Vec<IndexedSession>> {
    ensure_state_dir(&deps.db_path)?;
    let lock_path = lock::lock_path_for(&deps.db_path);
    let _lock = lock::acquire_blocking(&lock_path)?;
    let (mut db, full_build) = db::open_rw(&deps.db_path)?;
    catch_up(deps, &mut db, full_build, &mut |_| {})?;
    Ok(indexed_sessions(&db)?)
}

fn indexed_sessions(db: &db::Db) -> rusqlite::Result<Vec<IndexedSession>> {
    Ok(db
        .session_liveness()?
        .into_iter()
        .map(|(session_id, live)| IndexedSession { session_id, live })
        .collect())
}

/// `conversations search`: catch up, then query. `on_full_build` fires
/// when this call starts a full build itself; the search then waits for the
/// build to finish (§4.6). No query (None or blank) = browse = all
/// conversations, newest first.
pub fn run_search(
    deps: &Deps,
    query: Option<&str>,
    on_full_build: &mut dyn FnMut(),
) -> anyhow::Result<Vec<db::ConversationRow>> {
    run_search_with_sessions(deps, query, on_full_build).map(|(rows, _)| rows)
}

/// `run_search`, also returning every indexed conversation after the
/// catch-up (newest first), whatever the query matched.
pub fn run_search_with_sessions(
    deps: &Deps,
    query: Option<&str>,
    on_full_build: &mut dyn FnMut(),
) -> anyhow::Result<(Vec<db::ConversationRow>, Vec<IndexedSession>)> {
    let terms = match parse_query(query.unwrap_or("")) {
        Query::Browse => Vec::new(),
        Query::Terms(t) => t,
    };
    ensure_state_dir(&deps.db_path)?;
    let lock_path = lock::lock_path_for(&deps.db_path);
    // Wait for whoever is building; full builds too — partial results are
    // never returned (§4.6). The lock is held through the queries so the
    // result set matches the catch-up this call just did.
    let _lock = lock::acquire_blocking(&lock_path)?;
    let (mut db, full_build) = db::open_rw(&deps.db_path)?;
    if full_build {
        on_full_build();
    }
    catch_up(deps, &mut db, full_build, &mut |_| {})?;
    let sessions = indexed_sessions(&db)?;

    if terms.is_empty() {
        return Ok((db.all_conversations()?, sessions));
    }
    // One independent query per term, intersected in code — no branching
    // on term-length combinations, and serial is enough (§4.6). The
    // messages that hold a term are kept for the excerpts.
    let mut ids: Option<HashSet<String>> = None;
    let mut candidates: HashMap<String, Vec<excerpt::Candidate>> = HashMap::new();
    for term in &terms {
        let matched = db.term_matches(term)?;
        for (session_id, message) in matched.messages {
            let list = candidates.entry(session_id).or_default();
            if !list.iter().any(|m| m.seq == message.seq) {
                list.push(message);
            }
        }
        ids = Some(match ids {
            None => matched.sessions,
            Some(acc) => acc.intersection(&matched.sessions).cloned().collect(),
        });
        if ids.as_ref().is_some_and(HashSet::is_empty) {
            return Ok((Vec::new(), sessions));
        }
    }
    let mut rows = db.conversations_by_ids(&ids.unwrap_or_default())?;
    for row in &mut rows {
        if let Some(messages) = candidates.get(&row.session_id) {
            row.excerpt = excerpt::excerpt(messages, &terms);
        }
    }
    Ok((rows, sessions))
}

/// `conversations show`: DB read only, no catch-up (§4.6). `Ok(None)` =
/// the session id is not in the index — a missing DB or missing
/// tables read as an empty index.
pub fn run_show(deps: &Deps, session_id: &str) -> anyhow::Result<Option<db::ShowResult>> {
    let db = match db::open_ro(&deps.db_path) {
        Ok(db) => db,
        // No DB file yet = empty index = not found.
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ffi::ErrorCode::CannotOpen =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    match db.show(session_id) {
        Ok(v) => Ok(v),
        // A DB without our tables (e.g. created but never built) is an
        // empty index, not an internal error.
        Err(rusqlite::Error::SqliteFailure(_, Some(ref msg))) if msg.contains("no such table") => {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Query parsing (§4.6): trim surrounding whitespace (ASCII and ideographic
/// — `char::is_whitespace` covers U+3000), split on whitespace, AND the
/// terms. Every term of 1+ characters counts; no term-count limit. A
/// non-blank query therefore always has at least one term.
#[derive(Debug, PartialEq, Eq)]
pub enum Query {
    /// Blank query: browse (all conversations).
    Browse,
    Terms(Vec<String>),
}

pub fn parse_query(query: &str) -> Query {
    // NFC before anything else (4.6 / 8.38(12)): IME input arrives in the
    // decomposed form on macOS, and the corpus is stored composed - both
    // sides of the match normalize (the app also normalizes before dispatch;
    // this covers every other entry path, e.g. a terminal).
    use unicode_normalization::UnicodeNormalization;
    let normalized: String = query.nfc().collect();
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Query::Browse;
    }
    Query::Terms(trimmed.split_whitespace().map(str::to_string).collect())
}

/// One transcript file found by the stat sweep.
#[derive(Debug, Clone)]
struct SweptFile {
    session_id: String,
    path: PathBuf,
    mtime_ns: i64,
    updated_at: i64,
    size: i64,
}

/// Stat sweep of `<projects>/<slug>/<session_id>.jsonl` (§4.6's source
/// pattern — exactly one directory level; deeper `subagents/*.jsonl` files
/// are sidechain transcripts, not conversations). Missing root = no
/// conversations. mtime is compared at nanosecond precision (M34 brief).
fn sweep(projects_dir: &Path) -> io::Result<Vec<SweptFile>> {
    let mut out: Vec<SweptFile> = Vec::new();
    let slugs = match std::fs::read_dir(projects_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for slug in slugs.flatten() {
        let slug_path = slug.path();
        if !slug_path.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&slug_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue; // vanished mid-sweep
            };
            if !meta.is_file() {
                continue;
            }
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let since_epoch = modified
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            out.push(SweptFile {
                session_id: stem.to_string(),
                path,
                mtime_ns: since_epoch.as_nanos() as i64,
                updated_at: since_epoch.as_secs() as i64,
                size: meta.len() as i64,
            });
        }
    }
    // Newest first: both the processing order (§4.4) and, should the same
    // session id ever appear under two slugs, a deterministic winner (the
    // newer file) via the dedup below.
    out.sort_by_key(|f| std::cmp::Reverse(f.mtime_ns));
    let mut seen = HashSet::new();
    out.retain(|f| seen.insert(f.session_id.clone()));
    Ok(out)
}

struct CatchUpOutcome {
    indexed: u64,
    removed: u64,
}

/// The catch-up (§4.6): stat sweep -> full re-read of changed files with
/// wholesale row replacement (one commit per conversation) -> removal of
/// vanished files -> live/past flag update. Caller must hold the flock.
/// `full_build` is what `db::open_rw` reported for this open.
///
/// A re-read file without a human utterance (§8.64), or one only driven
/// non-interactively — every `entrypoint` line holds `sdk-cli` (§8.67) — is
/// not a conversation (§4.6): it is not registered (a conversation
/// registered under its session id is dropped), and only its stat is
/// recorded, so the diff skips it until it changes like any other file.
fn catch_up(
    deps: &Deps,
    db: &mut db::Db,
    full_build: bool,
    emit: &mut dyn FnMut(ProgressEvent),
) -> anyhow::Result<CatchUpOutcome> {
    let swept = sweep(&deps.projects_dir)?;
    let conversations = db.indexed_files()?;
    let unregistered = db.unregistered_files()?;

    let changed: Vec<&SweptFile> = swept
        .iter()
        .filter(|f| {
            let current = db::IndexedFile {
                path: f.path.to_string_lossy().into_owned(),
                mtime_ns: f.mtime_ns,
                size: f.size,
            };
            let known = conversations
                .get(&f.session_id)
                .or_else(|| unregistered.get(&f.session_id));
            known != Some(&current)
        })
        .collect();
    let swept_ids: HashSet<&str> = swept.iter().map(|f| f.session_id.as_str()).collect();
    let vanished = |known: &HashMap<String, db::IndexedFile>| -> Vec<String> {
        known
            .keys()
            .filter(|id| !swept_ids.contains(id.as_str()))
            .cloned()
            .collect()
    };
    let removed_ids = vanished(&conversations);
    let vanished_unregistered_ids = vanished(&unregistered);

    let total = changed.len() as u64;
    db.reset_progress(total, full_build)?;
    emit(ProgressEvent::Start { total, full_build });

    let mut throttle_mark = Instant::now();
    let mut last_emitted_done: u64 = 0;
    let mut done: u64 = 0;
    let mut dropped: u64 = 0;
    for file in changed {
        // A file that vanished between sweep and read is simply skipped;
        // the next catch-up removes it (§4.6: skip and continue).
        if let Ok(content) = std::fs::read_to_string(&file.path) {
            let extracted = transcript::extract(&content);
            let path = file.path.to_string_lossy();
            if extracted.is_conversation() {
                let folder_label = extracted.cwd.as_deref().map(|cwd| {
                    shiibar_cc_proto::label::format_cwd_label_with_home(cwd, deps.home_dir.as_deref())
                });
                db.replace_conversation(
                    &file.session_id,
                    &path,
                    file.mtime_ns,
                    file.size,
                    file.updated_at,
                    &extracted,
                    folder_label.as_deref(),
                    done + 1,
                    total,
                )?;
            } else if db.record_unregistered_file(
                &file.session_id,
                &path,
                file.mtime_ns,
                file.size,
                done + 1,
                total,
            )? {
                dropped += 1;
            }
        }
        done += 1;
        if done - last_emitted_done >= PROGRESS_EMIT_FILES
            || throttle_mark.elapsed() >= PROGRESS_EMIT_INTERVAL
        {
            emit(ProgressEvent::Progress { done, total });
            last_emitted_done = done;
            throttle_mark = Instant::now();
        }
    }

    for id in &removed_ids {
        db.remove_conversation(id)?;
    }
    // Forgetting the record of a vanished non-conversation file is not a
    // removed conversation, so it does not count toward `removed` (§4.4).
    for id in &vanished_unregistered_ids {
        db.remove_unregistered_file(id)?;
    }

    let live = live::live_session_ids(&deps.sessions_dir, deps.probe.as_ref());
    db.update_live_flags(&live)?;

    Ok(CatchUpOutcome {
        indexed: done,
        removed: removed_ids.len() as u64 + dropped,
    })
}

/// Block on the flock in a helper thread and, while waiting, relay the
/// lock holder's progress from the meta table as our own stream (§4.4:
/// callers get the same shape from whichever `index` they invoked). The
/// reads are read-only best effort: no DB, no tables, or an old schema
/// version all read as "no progress yet".
fn wait_relaying_progress(
    lock_path: &Path,
    db_path: &Path,
    emit: &mut dyn FnMut(ProgressEvent),
) -> anyhow::Result<lock::CatchUpLock> {
    let (tx, rx) = mpsc::channel();
    let lock_path = lock_path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(lock::acquire_blocking(&lock_path));
    });
    let mut last: Option<db::BuildProgress> = None;
    loop {
        match rx.recv_timeout(RELAY_POLL_INTERVAL) {
            Ok(result) => return Ok(result?),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let Some(now) = read_progress_best_effort(db_path) else {
                    continue;
                };
                let db::BuildProgress {
                    done,
                    total,
                    full_build,
                } = now;
                // A new total or a new build kind = a (new) builder's start;
                // the relayed start carries the builder's flag (§4.4).
                if last.map(|p| (p.total, p.full_build)) != Some((total, full_build)) {
                    emit(ProgressEvent::Start { total, full_build });
                }
                if last != Some(now) {
                    emit(ProgressEvent::Progress { done, total });
                    last = Some(now);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                anyhow::bail!("lock waiter thread terminated unexpectedly");
            }
        }
    }
}

fn read_progress_best_effort(db_path: &Path) -> Option<db::BuildProgress> {
    db::open_ro(db_path).ok()?.read_progress()
}

/// Create the state dir with 0700 if missing (§4.6; same rule as the rest
/// of the state dir).
fn ensure_state_dir(db_path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let Some(parent) = db_path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() || parent.exists() {
        return Ok(());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_query_normalizes_to_nfc() {
        // 4.6 / 8.38(12): a decomposed query (hi + U+3099) parses to the
        // composed term (bi), so matching is composition-form independent.
        match super::parse_query("\u{30D2}\u{3099}\u{30B9}") {
            super::Query::Terms(terms) => assert_eq!(terms, vec!["\u{30D3}\u{30B9}".to_string()]),
            other => panic!("expected terms, got {other:?}"),
        }
    }

    use super::*;

    #[test]
    fn parse_query_blank_is_browse() {
        assert_eq!(parse_query(""), Query::Browse);
        assert_eq!(parse_query("   "), Query::Browse);
        // Ideographic space (U+3000) counts as whitespace.
        assert_eq!(parse_query("\u{3000}\u{3000}"), Query::Browse);
    }

    #[test]
    fn parse_query_trims_and_splits_on_ascii_and_ideographic_space() {
        assert_eq!(
            parse_query("  rust\u{3000}sqlite "),
            Query::Terms(vec!["rust".to_string(), "sqlite".to_string()])
        );
    }

    #[test]
    fn parse_query_keeps_one_character_terms() {
        assert_eq!(
            parse_query("a rust b"),
            Query::Terms(vec!["a".to_string(), "rust".to_string(), "b".to_string()])
        );
        assert_eq!(parse_query("x"), Query::Terms(vec!["x".to_string()]));
        // One multi-byte character is one term.
        assert_eq!(
            parse_query("\u{3000}\u{691c}\u{3000}"),
            Query::Terms(vec!["\u{691c}".to_string()])
        );
    }

    #[test]
    fn parse_query_counts_characters_not_bytes() {
        // Two Japanese characters = a valid term (multi-byte in UTF-8).
        assert_eq!(
            parse_query("\u{691c}\u{7d22}"),
            Query::Terms(vec!["\u{691c}\u{7d22}".to_string()])
        );
    }
}
