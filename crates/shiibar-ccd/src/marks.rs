//! The starred and archived lists of conversations (DESIGN.md §4.2, §4.6):
//! the list operations, and the persistence to `conversation-marks.json` in
//! the state dir (atomic tmp + rename, like `state.json`).
//!
//! Not stored in the conversations index DB: the index is a cache that is
//! rebuilt on its own, and a rebuild would lose them (§4.6).

use serde::{Deserialize, Serialize};
use shiibar_cc_proto::{Marks, StarEdge, StarPosition};
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

/// Why a mark request was refused (§4.2). The wire reason is `as_str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkError {
    NotFound,
    Archived,
    Live,
}

impl MarkError {
    pub fn as_str(self) -> &'static str {
        match self {
            MarkError::NotFound => shiibar_cc_proto::MARK_NOT_FOUND,
            MarkError::Archived => shiibar_cc_proto::MARK_ARCHIVED,
            MarkError::Live => shiibar_cc_proto::MARK_LIVE,
        }
    }
}

/// The on-disk shape of `conversation-marks.json`.
#[derive(Debug, Serialize, Deserialize)]
struct MarksFile {
    starred: Vec<String>,
    archived: Vec<String>,
}

/// The result of reading the marks file.
#[derive(Debug, PartialEq, Eq)]
pub enum Loaded {
    /// No file: both lists are empty.
    Missing,
    Read(Marks),
    /// The file could not be read or is not the expected shape: both lists
    /// are empty, and the next change overwrites the file (§4.2).
    Invalid(String),
}

/// Read `path`. A session id that appears more than once keeps only its
/// first occurrence (§4.2).
pub fn load(path: &Path) -> Loaded {
    let contents = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        Err(e) => return Loaded::Invalid(e.to_string()),
    };
    match serde_json::from_str::<MarksFile>(&contents) {
        Ok(file) => Loaded::Read(Marks {
            starred: dedup(file.starred),
            archived: dedup(file.archived),
        }),
        Err(e) => Loaded::Invalid(e.to_string()),
    }
}

/// Atomically write `marks` to `path` (tmp file + rename).
pub fn save(path: &Path, marks: &Marks) -> anyhow::Result<()> {
    let file = MarksFile {
        starred: marks.starred.clone(),
        archived: marks.archived.clone(),
    };
    let json = serde_json::to_vec_pretty(&file)?;
    let tmp_path = path.with_extension("json.tmp");
    {
        let mut tmp = std::fs::File::create(&tmp_path)?;
        tmp.write_all(&json)?;
        tmp.sync_all()?;
    }
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

/// Keep the first occurrence of each session id, in order.
fn dedup(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(id.clone())).collect()
}

/// Star `session_id` at `position`, or move it there when it is already
/// starred (§4.2). The caller has checked the session id and `before`.
/// Returns whether the starred list changed.
pub fn star(marks: &mut Marks, session_id: &str, position: &StarPosition) -> bool {
    let before_change = marks.starred.clone();
    marks.starred.retain(|id| id != session_id);
    let index = match position {
        StarPosition::Edge(StarEdge::Top) => 0,
        StarPosition::Edge(StarEdge::Bottom) => marks.starred.len(),
        StarPosition::Before { before } => marks
            .starred
            .iter()
            .position(|id| id == before)
            // `before` is the moved conversation itself: its place.
            .or_else(|| before_change.iter().position(|id| id == session_id))
            .unwrap_or(marks.starred.len()),
    };
    marks.starred.insert(index, session_id.to_string());
    marks.starred != before_change
}

/// Remove `session_id` from `list`. Returns whether it was there.
pub fn remove(list: &mut Vec<String>, session_id: &str) -> bool {
    let len = list.len();
    list.retain(|id| id != session_id);
    list.len() != len
}

/// Archive `session_id`: first in the archived list, and no longer starred
/// (§4.2). Returns whether anything changed (false when already archived).
pub fn archive(marks: &mut Marks, session_id: &str) -> bool {
    if marks.archived.iter().any(|id| id == session_id) {
        return false;
    }
    marks.archived.insert(0, session_id.to_string());
    remove(&mut marks.starred, session_id);
    true
}

/// Drop every session id that is not in `indexed` from both lists, keeping
/// the order of the rest (§4.6: a star or an archive does not keep a
/// conversation from being deleted). Returns whether anything changed.
pub fn drop_unindexed(marks: &mut Marks, indexed: &HashSet<&str>) -> bool {
    let before = (marks.starred.len(), marks.archived.len());
    marks.starred.retain(|id| indexed.contains(id.as_str()));
    marks.archived.retain(|id| indexed.contains(id.as_str()));
    before != (marks.starred.len(), marks.archived.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(starred: &[&str], archived: &[&str]) -> Marks {
        Marks {
            starred: starred.iter().map(|s| s.to_string()).collect(),
            archived: archived.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn before(id: &str) -> StarPosition {
        StarPosition::Before { before: id.to_string() }
    }

    const TOP: StarPosition = StarPosition::Edge(StarEdge::Top);
    const BOTTOM: StarPosition = StarPosition::Edge(StarEdge::Bottom);

    #[test]
    fn star_adds_at_the_requested_position() {
        let mut m = marks(&["a", "b"], &[]);
        assert!(star(&mut m, "x", &BOTTOM));
        assert_eq!(m.starred, ["a", "b", "x"]);
        assert!(star(&mut m, "y", &TOP));
        assert_eq!(m.starred, ["y", "a", "b", "x"]);
        assert!(star(&mut m, "z", &before("b")));
        assert_eq!(m.starred, ["y", "a", "z", "b", "x"]);
    }

    #[test]
    fn star_of_a_starred_conversation_moves_it() {
        let mut m = marks(&["a", "b", "c"], &[]);
        assert!(star(&mut m, "c", &before("a")));
        assert_eq!(m.starred, ["c", "a", "b"]);
        assert!(star(&mut m, "c", &BOTTOM));
        assert_eq!(m.starred, ["a", "b", "c"]);
        assert!(star(&mut m, "a", &before("c")));
        assert_eq!(m.starred, ["b", "a", "c"]);
    }

    #[test]
    fn star_reports_no_change_when_the_order_stays() {
        let mut m = marks(&["a", "b", "c"], &[]);
        assert!(!star(&mut m, "a", &TOP));
        assert!(!star(&mut m, "c", &BOTTOM));
        assert!(!star(&mut m, "b", &before("c")));
        assert!(!star(&mut m, "b", &before("b")));
        assert_eq!(m.starred, ["a", "b", "c"]);
    }

    #[test]
    fn archive_puts_it_first_and_removes_the_star() {
        let mut m = marks(&["a", "b"], &["old"]);
        assert!(archive(&mut m, "a"));
        assert_eq!(m, marks(&["b"], &["a", "old"]));
        assert!(!archive(&mut m, "a"));
        assert_eq!(m, marks(&["b"], &["a", "old"]));
    }

    #[test]
    fn drop_unindexed_keeps_the_order_of_the_rest() {
        let mut m = marks(&["a", "gone", "b"], &["c", "gone2", "d"]);
        let indexed: HashSet<&str> = ["a", "b", "c", "d"].into_iter().collect();
        assert!(drop_unindexed(&mut m, &indexed));
        assert_eq!(m, marks(&["a", "b"], &["c", "d"]));
        assert!(!drop_unindexed(&mut m, &indexed));
    }

    #[test]
    fn load_reads_a_saved_file_and_drops_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conversation-marks.json");
        assert_eq!(load(&path), Loaded::Missing);
        std::fs::write(&path, r#"{"starred":["a","b","a"],"archived":["c","c"]}"#).unwrap();
        assert_eq!(load(&path), Loaded::Read(marks(&["a", "b"], &["c"])));
        save(&path, &marks(&["x"], &["y"])).unwrap();
        assert_eq!(load(&path), Loaded::Read(marks(&["x"], &["y"])));
    }

    #[test]
    fn load_treats_an_unreadable_or_unexpected_file_as_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conversation-marks.json");
        for contents in ["not json", r#"{"starred":"a","archived":[]}"#, r#"[1,2]"#, r#"{"starred":[1]}"#] {
            std::fs::write(&path, contents).unwrap();
            assert!(matches!(load(&path), Loaded::Invalid(_)), "{contents}");
        }
        // A directory in place of the file cannot be read.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(load(&path), Loaded::Invalid(_)));
    }
}
