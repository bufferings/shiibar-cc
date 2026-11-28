//! shiibar-cc's command implementations, as a library: `main.rs` is a thin
//! wrapper (arg parsing + the real socket path), so integration tests can
//! call these directly with a temp socket path without spawning the
//! compiled binary. Every command but `setup` only sends the daemon
//! requests: the terminal operations, reconcile, the conversations index
//! and doctor run in the daemon (DESIGN.md §4.4). `setup` installs or
//! updates the hooks plugin with the Claude Code CLI and needs no daemon.

pub mod conversations_cmd;
pub mod daemon;
pub mod doctor_cmd;
pub mod exitcode;
pub mod focus_cmd;
pub mod list_cmd;
pub mod reconcile_cmd;
pub mod remove_cmd;
pub mod resume_cmd;
pub mod seen_cmd;
pub mod setup_cmd;
pub mod subscribe_cmd;
