//! shiibar daemon: holds agent state and broadcasts events over a Unix
//! socket, keeps the state matched to reality (reconcile and its gather),
//! and runs the terminal operations, the conversations index and search,
//! and the doctor checks for its clients.
//!
//! The terminal modules (`iterm2` / `apple_terminal` / `ghostty`, behind the
//! `terminal` dispatch) are the ONLY places that know about iTerm2 /
//! Terminal.app / Ghostty / AppleScript (design principle 2), and
//! `conversations` is the only place that knows about transcripts and
//! SQLite.
//!
//! Spec: docs/DESIGN.md §3 (state model), §4.2 (protocol, operations),
//! §4.3 (terminal modules), §4.6 (conversations).
//!
//! Split into a lib + thin `main.rs` so integration tests (`tests/`) can
//! drive a real in-process server (bind a listener in a temp state dir,
//! connect real `tokio::net::UnixStream` clients) without spawning the
//! compiled binary.

pub mod apple_terminal;
pub mod clock;
pub mod conversations;
pub mod core;
pub mod doctor;
pub mod gather;
pub mod ghostty;
pub mod iterm2;
pub mod logging;
pub mod marks;
pub mod merge;
pub mod operations;
pub mod paths;
pub mod reconcile;
pub mod report;
pub mod server;
pub mod state;
pub mod terminal;
pub mod transitions;
pub mod worker;
