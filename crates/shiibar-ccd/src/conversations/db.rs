//! The conversations index: one SQLite file (FTS5 + trigram) in the state
//! dir (DESIGN.md §4.6). The schema is PRIVATE to this module — the public
//! contract is the requests' JSON only (§4.2, §4.4), so anything here may
//! change freely behind a schema-version bump.
//!
//! SQLite discipline (§4.6): WAL mode; writes use BEGIN IMMEDIATE; one
//! commit per conversation; the lock wait is set explicitly (5s, not the
//! default); a full rebuild recreates the tables INSIDE the same
//! connection instead of deleting the file (no delete race with concurrent
//! readers). The schema-version row is part of the very first commit, so
//! an interrupted rebuild converges: the next run sees the right version
//! and simply diff-indexes whatever is missing.

use crate::conversations::transcript::Extracted;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, ffi, params};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

/// Extractor schema version: bump when the extraction rules or the table
/// shapes change; a mismatch triggers an automatic full rebuild.
// v2: message/meta text is NFC-normalized at insert (DESIGN.md 4.6 /
// 8.38(12) - NFD dakuten from IME input never matched the composed index;
// the bump triggers the automatic full rebuild so every existing row gets
// normalized regardless of how it was written).
// v3: per-conversation `last_prompt` column (DESIGN.md 4.6 - head of the
// last human utterance, surfaced as search's `last_prompt`, 4.4); the bump
// rebuilds the index once so every existing row gets the new column.
// v4: files without a human utterance are not conversations (DESIGN.md
// 4.6 / 8.64) and are recorded in `unregistered_files` instead; the bump
// rebuilds the index once so conversations registered under the earlier
// rule without a human utterance are dropped.
// v5: files whose every `entrypoint` line holds `sdk-cli` (`claude -p`) are
// not conversations either (DESIGN.md 4.6 / 8.67); the bump rebuilds the
// index once so such conversations registered under the earlier rule are
// dropped.
// v6: the synthetic title + folder row holds the folder's display label
// (the last two path components, home-relative) instead of the whole cwd
// (DESIGN.md 4.6 "search"); the bump rebuilds the index once so a term in
// a hidden upper folder of an existing row stops matching.
// v7: the search matches `search_text`, the text a row shows: Claude's
// messages without their Markdown syntax, so a term only in a link target
// or other hidden syntax no longer matches (DESIGN.md 4.6 "search"); `text`
// keeps the message as written for `show`. The bump rebuilds the index once.
const SCHEMA_VERSION: i64 = 7;

/// Explicit SQLite lock wait (DESIGN.md §4.6: never rely on the default).
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The synthetic FTS row that makes the title and the folder label
/// searchable through the same term queries as the body; `show` filters it
/// out.
const META_ROLE: &str = "meta";

/// One `search` result row (the public fields of §4.4 come from here).
/// `excerpt` is filled by the search after the rows are read
/// (`excerpt::excerpt`); the table has no such column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationRow {
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub updated_at: i64,
    pub live: bool,
    pub last_prompt: Option<String>,
    pub excerpt: Option<String>,
}

/// The rows of one term's match (`Db::term_matches`): every session whose
/// indexed text holds the term, and the messages (the synthetic title and
/// folder row left out) that hold it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermMatches {
    pub sessions: HashSet<String>,
    pub messages: Vec<(String, crate::conversations::excerpt::Candidate)>,
}

/// One `show` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowResult {
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    /// Same value `search` returns for this conversation (§4.4).
    pub updated_at: i64,
    pub messages: Vec<ShowMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowMessage {
    pub seq: i64,
    pub role: String,
    pub text: String,
}

/// What the index knows about a file, for the stat sweep diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    pub path: String,
    pub mtime_ns: i64,
    pub size: i64,
}

pub struct Db {
    conn: Connection,
}

/// Open the index read-write, creating or rebuilding the schema as needed.
/// Returns the handle and whether this open decided a full build (fresh
/// DB, schema-version mismatch, or corruption recovery).
///
/// Only the catch-up lock holder may call this (DESIGN.md §4.4: waiting
/// readers are read-only best effort; corruption judgement and rebuild
/// belong to the holder alone).
pub fn open_rw(db_path: &Path) -> anyhow::Result<(Db, bool)> {
    match try_open_rw(db_path) {
        Ok(v) => Ok(v),
        Err(e) if is_corruption(&e) => {
            // The file is not (or no longer) a database. Recover by
            // truncating in place — NOT by deleting: an unlink would fork
            // the path from the inode a concurrent reader still has open
            // (§4.6 forbids file deletion for exactly that race).
            truncate_in_place(db_path)?;
            let (db, _) = try_open_rw(db_path)?;
            Ok((db, true))
        }
        Err(e) => Err(e.into()),
    }
}

fn try_open_rw(db_path: &Path) -> rusqlite::Result<(Db, bool)> {
    let conn = Connection::open(db_path)?;
    restrict_permissions(db_path);
    configure(&conn)?;
    let mut db = Db { conn };
    let full_build = db.ensure_schema()?;
    Ok((db, full_build))
}

/// Open read-only (used by `show` and by the progress relay).
pub fn open_ro(db_path: &Path) -> rusqlite::Result<Db> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(Db { conn })
}

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // WAL survives in the file; setting it every open is idempotent.
    conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    Ok(())
}

/// The DB file is 0600 explicitly (DESIGN.md §4.6: no looser than the
/// transcripts it copies from). Best effort — a failure here must not
/// break indexing itself.
fn restrict_permissions(db_path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600));
}

fn is_corruption(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(ffi::Error { code, .. }, _)
            if *code == ffi::ErrorCode::NotADatabase
                || *code == ffi::ErrorCode::DatabaseCorrupt
    )
}

/// Truncate the DB and its WAL sidecars to zero length (same inodes kept —
/// see `open_rw`). A zero-length file is a valid empty database.
fn truncate_in_place(db_path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = db_path.as_os_str().to_os_string();
        name.push(suffix);
        let path = std::path::PathBuf::from(name);
        match std::fs::OpenOptions::new().write(true).open(&path) {
            Ok(f) => f.set_len(0)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl Db {
    /// Create the schema if absent, or recreate it on a version mismatch.
    /// Returns true when the schema was (re)created now = full build.
    fn ensure_schema(&mut self) -> rusqlite::Result<bool> {
        let version: Option<i64> = match self.conn.query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |row| row.get::<_, String>(0),
        ) {
            Ok(v) => v.parse::<i64>().ok(),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(rusqlite::Error::SqliteFailure(_, Some(ref msg)))
                if msg.contains("no such table") =>
            {
                None
            }
            Err(e) => return Err(e),
        };
        if version == Some(SCHEMA_VERSION) {
            return Ok(false);
        }
        self.recreate_schema()?;
        Ok(true)
    }

    /// Drop and recreate everything in one IMMEDIATE transaction whose
    /// first commit already contains the schema-version row (§4.6).
    fn recreate_schema(&mut self) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "DROP TABLE IF EXISTS conversations;
             DROP TABLE IF EXISTS messages;
             DROP TABLE IF EXISTS unregistered_files;
             DROP TABLE IF EXISTS meta;
             CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE conversations(
                 session_id TEXT PRIMARY KEY,
                 path       TEXT NOT NULL,
                 mtime_ns   INTEGER NOT NULL,
                 size       INTEGER NOT NULL,
                 cwd        TEXT,
                 title      TEXT,
                 live       INTEGER NOT NULL DEFAULT 0,
                 updated_at INTEGER NOT NULL,
                 last_prompt TEXT
             );
             -- Files read by the catch-up that hold no human utterance
             -- (DESIGN.md 4.6): only their stat is kept, so an unchanged
             -- file is not re-read on every catch-up. A session id is in
             -- at most one of `conversations` and `unregistered_files`.
             CREATE TABLE unregistered_files(
                 session_id TEXT PRIMARY KEY,
                 path       TEXT NOT NULL,
                 mtime_ns   INTEGER NOT NULL,
                 size       INTEGER NOT NULL
             );
             CREATE VIRTUAL TABLE messages USING fts5(
                 search_text,
                 text       UNINDEXED,
                 session_id UNINDEXED,
                 seq        UNINDEXED,
                 role       UNINDEXED,
                 tokenize='trigram'
             );",
        )?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES('schema_version', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )?;
        tx.commit()
    }

    /// The registered conversations' files, keyed by session id (for the
    /// diff).
    pub fn indexed_files(&self) -> rusqlite::Result<HashMap<String, IndexedFile>> {
        self.files_in("conversations")
    }

    /// The files recorded as not being conversations (no human utterance —
    /// DESIGN.md §4.6), keyed by session id (for the diff).
    pub fn unregistered_files(&self) -> rusqlite::Result<HashMap<String, IndexedFile>> {
        self.files_in("unregistered_files")
    }

    fn files_in(&self, table: &str) -> rusqlite::Result<HashMap<String, IndexedFile>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT session_id, path, mtime_ns, size FROM {table}"
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                IndexedFile {
                    path: row.get(1)?,
                    mtime_ns: row.get(2)?,
                    size: row.get(3)?,
                },
            ))
        })?;
        rows.collect()
    }

    /// Replace one conversation wholesale — its row, its FTS rows, and the
    /// progress counter — in a single per-conversation commit (§4.6).
    /// `folder_label` is the display label of the conversation's cwd
    /// (§4.5): the folder text the search matches.
    #[allow(clippy::too_many_arguments)]
    pub fn replace_conversation(
        &mut self,
        session_id: &str,
        path: &str,
        mtime_ns: i64,
        size: i64,
        updated_at: i64,
        extracted: &Extracted,
        folder_label: Option<&str>,
        progress_done: u64,
        progress_total: u64,
    ) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM messages WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "DELETE FROM conversations WHERE session_id = ?1",
            params![session_id],
        )?;
        // A file that became a conversation (it gained a human utterance,
        // or a line with an `entrypoint` other than `sdk-cli`) moves from
        // the unregistered record to the conversations in the same commit.
        tx.execute(
            "DELETE FROM unregistered_files WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "INSERT INTO conversations(session_id, path, mtime_ns, size, cwd, title, live, updated_at, last_prompt)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8)",
            params![
                session_id,
                path,
                mtime_ns,
                size,
                extracted.cwd,
                extracted.title,
                updated_at,
                extracted.last_prompt
            ],
        )?;
        // Synthetic row: the title and the folder label share the body's
        // search path (`show` filters it). Only the label is indexed, not
        // the whole cwd, so a term matches the folder only where the row
        // shows it (§4.6 "search").
        let meta_text = format!(
            "{}\n{}",
            extracted.title.as_deref().unwrap_or(""),
            folder_label.unwrap_or("")
        );
        if !meta_text.trim().is_empty() {
            tx.execute(
                "INSERT INTO messages(search_text, text, session_id, seq, role) VALUES(?1, ?1, ?2, '-1', ?3)",
                params![to_nfc(&meta_text).as_ref(), session_id, META_ROLE],
            )?;
        }
        for (seq, m) in extracted.messages.iter().enumerate() {
            // NFC at the matching boundary (4.6 / 8.38(12)): this table IS
            // the FTS/LIKE corpus, and `show` reads it back, so the whole
            // pipeline (index, search, display, in-body hits) agrees on the
            // composed form.
            // `search_text` is what the search matches: the text the row and
            // the conversation pane show (Claude's Markdown syntax removed,
            // as in the excerpt), so every result shows where it matched.
            let text = to_nfc(&m.text);
            let search_text = crate::conversations::excerpt::search_text(m.role.as_str(), &text);
            tx.execute(
                "INSERT INTO messages(search_text, text, session_id, seq, role) VALUES(?1, ?2, ?3, ?4, ?5)",
                params![search_text, text.as_ref(), session_id, seq.to_string(), m.role.as_str()],
            )?;
        }
        write_progress(&tx, progress_done, progress_total)?;
        tx.commit()
    }

    /// Record a re-read file that is not a conversation — no human
    /// utterance, or only driven non-interactively (DESIGN.md §4.6): drop
    /// the conversation registered under its session id, if any, and keep only the file's stat so it is not re-read until it
    /// changes. One commit, together with the progress counter. Returns
    /// whether a registered conversation was dropped (it counts toward the
    /// `removed` of the `done` event — §4.4).
    pub fn record_unregistered_file(
        &mut self,
        session_id: &str,
        path: &str,
        mtime_ns: i64,
        size: i64,
        progress_done: u64,
        progress_total: u64,
    ) -> rusqlite::Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM messages WHERE session_id = ?1",
            params![session_id],
        )?;
        let dropped = tx.execute(
            "DELETE FROM conversations WHERE session_id = ?1",
            params![session_id],
        )? > 0;
        tx.execute(
            "INSERT INTO unregistered_files(session_id, path, mtime_ns, size)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(session_id) DO UPDATE SET
                 path = excluded.path, mtime_ns = excluded.mtime_ns, size = excluded.size",
            params![session_id, path, mtime_ns, size],
        )?;
        write_progress(&tx, progress_done, progress_total)?;
        tx.commit()?;
        Ok(dropped)
    }

    /// Forget the record of a vanished file that was not a conversation.
    pub fn remove_unregistered_file(&mut self, session_id: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM unregistered_files WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(())
    }

    pub fn remove_conversation(&mut self, session_id: &str) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM messages WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.execute(
            "DELETE FROM conversations WHERE session_id = ?1",
            params![session_id],
        )?;
        tx.commit()
    }

    /// Reset the build progress rows (start of a catch-up). `full_build`
    /// is recorded next to the counters so a relaying waiter reports the
    /// builder's value in its own `start` event (DESIGN.md §4.4).
    pub fn reset_progress(&mut self, total: u64, full_build: bool) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_progress(&tx, 0, total)?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES('progress_full_build', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![if full_build { "1" } else { "0" }],
        )?;
        tx.commit()
    }

    /// Build progress as recorded by the current lock holder, if the DB
    /// speaks the current schema version. Used by waiting `index`
    /// processes to relay progress (§4.4) — any failure reads as None.
    pub fn read_progress(&self) -> Option<BuildProgress> {
        let version: String = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get(0),
            )
            .ok()?;
        if version.parse::<i64>().ok()? != SCHEMA_VERSION {
            return None;
        }
        let get = |key: &str| -> Option<u64> {
            self.conn
                .query_row(
                    "SELECT value FROM meta WHERE key = ?1",
                    params![key],
                    |row| row.get::<_, String>(0),
                )
                .ok()?
                .parse()
                .ok()
        };
        Some(BuildProgress {
            done: get("progress_done")?,
            total: get("progress_total")?,
            // A missing flag (no catch-up recorded one yet) reads as an
            // incremental build.
            full_build: get("progress_full_build") == Some(1),
        })
    }

    /// Set the live flags: everything in `live` is 1, the rest 0 (§4.6).
    pub fn update_live_flags(&mut self, live: &HashSet<String>) -> rusqlite::Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("UPDATE conversations SET live = 0 WHERE live != 0", [])?;
        {
            let mut stmt = tx.prepare("UPDATE conversations SET live = 1 WHERE session_id = ?1")?;
            for id in live {
                stmt.execute(params![id])?;
            }
        }
        tx.commit()
    }

    /// All conversations, newest first (browse).
    pub fn all_conversations(&self) -> rusqlite::Result<Vec<ConversationRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id, cwd, title, updated_at, live, last_prompt FROM conversations
             ORDER BY updated_at DESC, session_id",
        )?;
        let rows = stmt.query_map([], row_to_conversation)?;
        rows.collect()
    }

    /// Every conversation's session id and live flag, newest first (for
    /// the starred and archived lists, §4.6).
    pub fn session_liveness(&self) -> rusqlite::Result<Vec<(String, bool)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT session_id, live FROM conversations ORDER BY updated_at DESC, session_id")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0)))?;
        rows.collect()
    }

    /// Conversations whose ids are in `ids`, newest first.
    pub fn conversations_by_ids(
        &self,
        ids: &HashSet<String>,
    ) -> rusqlite::Result<Vec<ConversationRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; ids.len()].join(",");
        let sql = format!(
            "SELECT session_id, cwd, title, updated_at, live, last_prompt FROM conversations
             WHERE session_id IN ({placeholders})
             ORDER BY updated_at DESC, session_id"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params_vec: Vec<&dyn rusqlite::ToSql> =
            ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(params_vec.as_slice(), row_to_conversation)?;
        rows.collect()
    }

    /// Session ids whose indexed text contains `term` (case-insensitive
    /// substring). Terms of 1 or 2 characters go through LIKE (the only
    /// LIKE path; a trigram index cannot match them); 3+ characters use FTS
    /// MATCH with the term quoted as a phrase string so FTS5's query
    /// language cannot be injected (§4.6).
    pub fn sessions_matching_term(&self, term: &str) -> rusqlite::Result<HashSet<String>> {
        let (sql, param) = if term.chars().count() >= 3 {
            (
                "SELECT DISTINCT session_id FROM messages WHERE messages MATCH ?1",
                fts_phrase(term),
            )
        } else {
            (
                "SELECT DISTINCT session_id FROM messages WHERE search_text LIKE ?1 ESCAPE '\\'",
                like_pattern(term),
            )
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![param], |row| row.get::<_, String>(0))?;
        rows.collect()
    }

    /// The same match as `sessions_matching_term`, with the matching
    /// messages: the sessions (the title and folder row included) and the
    /// messages that hold the term, for the excerpt (§4.6 "search").
    pub fn term_matches(&self, term: &str) -> rusqlite::Result<TermMatches> {
        let (sql, param) = if term.chars().count() >= 3 {
            (
                "SELECT session_id, seq, role, text FROM messages WHERE messages MATCH ?1",
                fts_phrase(term),
            )
        } else {
            (
                "SELECT session_id, seq, role, text FROM messages WHERE search_text LIKE ?1 ESCAPE '\\'",
                like_pattern(term),
            )
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![param], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut matches = TermMatches::default();
        for row in rows {
            let (session_id, seq, role, text) = row?;
            matches.sessions.insert(session_id.clone());
            if role != META_ROLE {
                let seq = seq.parse::<i64>().unwrap_or_default();
                matches
                    .messages
                    .push((session_id, crate::conversations::excerpt::Candidate { seq, role, text }));
            }
        }
        Ok(matches)
    }

    /// One conversation's full utterance sequence (§4.4's `show`): None
    /// when the session id is not in the index.
    pub fn show(&self, session_id: &str) -> rusqlite::Result<Option<ShowResult>> {
        let head = self.conn.query_row(
            "SELECT cwd, title, updated_at FROM conversations WHERE session_id = ?1",
            params![session_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        );
        let (cwd, title, updated_at) = match head {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut stmt = self.conn.prepare(
            "SELECT seq, role, text FROM messages
             WHERE session_id = ?1 AND role != ?2
             ORDER BY CAST(seq AS INTEGER)",
        )?;
        let rows = stmt.query_map(params![session_id, META_ROLE], |row| {
            Ok(ShowMessage {
                seq: row.get::<_, String>(0)?.parse::<i64>().unwrap_or_default(),
                role: row.get(1)?,
                text: row.get(2)?,
            })
        })?;
        let messages = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some(ShowResult {
            session_id: session_id.to_string(),
            cwd,
            title,
            updated_at,
            messages,
        }))
    }
}

fn row_to_conversation(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationRow> {
    Ok(ConversationRow {
        session_id: row.get(0)?,
        cwd: row.get(1)?,
        title: row.get(2)?,
        updated_at: row.get(3)?,
        live: row.get::<_, i64>(4)? != 0,
        last_prompt: row.get(5)?,
        excerpt: None,
    })
}

/// Build progress recorded by the catch-up lock holder (§4.4 / §4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildProgress {
    pub done: u64,
    pub total: u64,
    pub full_build: bool,
}

/// Progress rows travel inside the caller's transaction so they commit
/// together with the conversation they describe (§4.6).
fn write_progress(tx: &rusqlite::Transaction<'_>, done: u64, total: u64) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO meta(key, value) VALUES('progress_done', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![done.to_string()],
    )?;
    tx.execute(
        "INSERT INTO meta(key, value) VALUES('progress_total', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![total.to_string()],
    )?;
    Ok(())
}

/// Quote a term as an FTS5 phrase string: wrap in double quotes, double
/// any internal double quotes. This neutralizes the whole FTS5 query
/// language (AND/OR/NEAR/*/^...).
fn fts_phrase(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

/// NFC normalization (4.6 / 8.38(12)): canonical-equivalent text must
/// match regardless of composition form. Borrow when already composed (the
/// common case) - the quick check avoids an allocation per message.
fn to_nfc(s: &str) -> std::borrow::Cow<'_, str> {
    use unicode_normalization::{is_nfc_quick, IsNormalized, UnicodeNormalization};
    match is_nfc_quick(s.chars()) {
        IsNormalized::Yes => std::borrow::Cow::Borrowed(s),
        _ => std::borrow::Cow::Owned(s.nfc().collect()),
    }
}

/// `%term%` with LIKE wildcards escaped (`\` is the ESCAPE character).
fn like_pattern(term: &str) -> String {
    let escaped = term
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_phrase_neutralizes_query_syntax() {
        assert_eq!(fts_phrase("abc"), "\"abc\"");
        assert_eq!(fts_phrase("ab\"cd"), "\"ab\"\"cd\"");
        assert_eq!(fts_phrase("a OR b"), "\"a OR b\"");
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("ab"), "%ab%");
        assert_eq!(like_pattern("a%"), "%a\\%%");
        assert_eq!(like_pattern("a_"), "%a\\_%");
        assert_eq!(like_pattern("a\\"), "%a\\\\%");
    }

    /// T1 (M34 brief): FTS5 + the trigram tokenizer must work through the
    /// libsqlite3 this binary actually links (the /usr/bin/sqlite3 CLI was
    /// verified separately — this test is about the linked dylib).
    #[test]
    fn linked_libsqlite3_supports_fts5_with_trigram() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE t USING fts5(body, tokenize='trigram');
             INSERT INTO t(body) VALUES('The quick brown fox jumps');
             INSERT INTO t(body) VALUES('conversations index in SQLite');",
        )
        .unwrap();
        let count = |q: &str| -> i64 {
            conn.query_row(
                "SELECT count(*) FROM t WHERE t MATCH ?1",
                params![q],
                |row| row.get(0),
            )
            .unwrap()
        };
        // Substring match (not word-boundary): the trigram tokenizer's
        // defining behavior.
        assert_eq!(count("\"uick brow\""), 1);
        assert_eq!(count("\"onversation\""), 1);
        // Case-insensitive by default.
        assert_eq!(count("\"QUICK\""), 1);
        assert_eq!(count("\"nothing here\""), 0);
    }

    // ---- NFC normalization at the matching boundary (4.6 / 8.38(12)) ----
    // CJK fixtures are written as unicode escapes to keep the source ASCII
    // (repo language rule). "left-navi" in katakana:
    //   NFC:  U+30EC U+30D5 U+30C8 U+30CA U+30D3          (bi composed)
    //   NFD:  U+30EC U+30D5 U+30C8 U+30CA U+30D2 U+3099   (hi + dakuten)
    // "left" (U+30EC U+30D5 U+30C8) carries no dakuten: NFC == NFD, the
    // control that masked the field bug.

    const NAVI_NFC: &str = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D3}";
    const NAVI_NFD: &str = "\u{30EC}\u{30D5}\u{30C8}\u{30CA}\u{30D2}\u{3099}";
    const LEFT: &str = "\u{30EC}\u{30D5}\u{30C8}";

    /// A Db in a temp dir with one conversation whose sole message is
    /// `text` (tests never touch the real state dir).
    fn db_with_message(dir: &tempfile::TempDir, text: &str) -> Db {
        let (mut db, _) = open_rw(&dir.path().join("test.db")).unwrap();
        let extracted = crate::conversations::transcript::Extracted {
            title: Some("t".to_string()),
            cwd: Some("/Users/example/demo".to_string()),
            messages: vec![crate::conversations::transcript::Message {
                role: crate::conversations::transcript::Role::Assistant,
                text: text.to_string(),
            }],
            last_prompt: None,
            non_interactive: false,
        };
        db.replace_conversation("s1", "/Users/example/demo/s1.jsonl", 1, 1, 1, &extracted, Some("example/demo"), 1, 1)
            .unwrap();
        db
    }

    fn matches(db: &Db, term: &str) -> bool {
        // The term goes through the same normalization as parse_query.
        use unicode_normalization::UnicodeNormalization;
        let normalized: String = term.nfc().collect();
        !db.sessions_matching_term(&normalized).unwrap().is_empty()
    }

    #[test]
    fn nfd_query_matches_nfc_text() {
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_message(&dir, &format!("see {NAVI_NFC} here"));
        assert!(matches(&db, NAVI_NFD), "a decomposed IME query must hit composed text");
        assert!(matches(&db, NAVI_NFC));
    }

    #[test]
    fn nfc_query_matches_nfd_text() {
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_message(&dir, &format!("see {NAVI_NFD} here"));
        assert!(matches(&db, NAVI_NFC), "a composed query must hit decomposed transcript text");
        assert!(matches(&db, NAVI_NFD));
    }

    #[test]
    fn composed_bi_equals_hi_plus_combining_dakuten() {
        // The exact field case: bi (U+30D3) == hi (U+30D2) + U+3099.
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_message(&dir, "na\u{30D2}\u{3099}bi text");
        assert!(matches(&db, "na\u{30D3}"));
    }

    #[test]
    fn dakuten_free_control_matches_either_way() {
        // "left" has identical NFC/NFD byte forms - the control that made
        // the field bug look app-specific.
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_message(&dir, &format!("{LEFT} nav"));
        assert!(matches(&db, LEFT));
    }

    #[test]
    fn show_returns_the_composed_form() {
        // The stored corpus is what `show` returns: composed, so the app's
        // rendered-text hits agree with the search (4.6).
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_message(&dir, NAVI_NFD);
        let shown = db.show("s1").unwrap().unwrap();
        assert_eq!(shown.messages[0].text, NAVI_NFC);
    }

    // ---- The search matches the shown text (4.6 "search") ----

    fn db_with_messages(dir: &tempfile::TempDir, messages: &[(crate::conversations::transcript::Role, &str)]) -> Db {
        let (mut db, _) = open_rw(&dir.path().join("test.db")).unwrap();
        let extracted = crate::conversations::transcript::Extracted {
            title: Some("t".to_string()),
            cwd: Some("/Users/example/demo".to_string()),
            messages: messages
                .iter()
                .map(|(role, text)| crate::conversations::transcript::Message { role: *role, text: text.to_string() })
                .collect(),
            last_prompt: None,
            non_interactive: false,
        };
        db.replace_conversation("s1", "/Users/example/demo/s1.jsonl", 1, 1, 1, &extracted, Some("example/demo"), 1, 1)
            .unwrap();
        db
    }

    #[test]
    fn a_term_only_in_a_link_target_of_claudes_message_does_not_match() {
        // The row and the pane show the link text, not its target: a match
        // there would list a conversation with no visible hit.
        use crate::conversations::transcript::Role;
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_messages(&dir, &[(Role::Assistant, "See [the advisory](https://blog.example.invalid/x) now")]);
        assert!(!matches(&db, "blog"), "FTS path (3+ characters)");
        assert!(!matches(&db, "bl"), "LIKE path (1-2 characters)");
        assert!(matches(&db, "advisory"), "the link text still matches");
        assert!(!db.term_matches("blog").unwrap().sessions.contains("s1"));
    }

    #[test]
    fn a_url_in_the_users_message_still_matches() {
        // The person's messages are shown as written (4.6), URL included.
        use crate::conversations::transcript::Role;
        let dir = tempfile::tempdir().unwrap();
        let db = db_with_messages(&dir, &[(Role::User, "https://blog.example.invalid/x what is this?")]);
        assert!(matches(&db, "blog"));
        assert!(matches(&db, "bl"));
    }

    #[test]
    fn show_returns_claudes_message_with_its_markdown() {
        // `show` renders Markdown, so it reads the message as written, not
        // the search text.
        use crate::conversations::transcript::Role;
        let dir = tempfile::tempdir().unwrap();
        let text = "See [the advisory](https://blog.example.invalid/x)";
        let db = db_with_messages(&dir, &[(Role::Assistant, text)]);
        assert_eq!(db.show("s1").unwrap().unwrap().messages[0].text, text);
    }
}
