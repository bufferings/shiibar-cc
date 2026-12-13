//! Client library for shiibar-ccd's socket: the connection, one-shot
//! requests and their responses, the `subscribe` stream, selector resolution
//! and cwd label formatting. It holds no terminal or conversation knowledge:
//! the daemon runs those operations (DESIGN.md §4.3).
//!
//! Spec: docs/DESIGN.md §4.2, §4.3.

pub mod connection;
/// The cwd label rule lives in shiibar-cc-proto (the daemon indexes the
/// same label — DESIGN.md §4.6); re-exported for the CLI.
pub use shiibar_cc_proto::label;
pub mod selector;

pub use connection::{
    ClientError, resolve_socket_path, resolve_state_dir,
};
pub use label::format_cwd_label;
pub use selector::{SelectError, Selector, resolve_selector};

use shiibar_cc_proto::{Agent, ListResponse, Request};
use std::path::Path;

/// `list` (DESIGN.md §4.2/§4.3): the current agent table.
pub fn list(socket_path: &Path) -> Result<Vec<Agent>, ClientError> {
    let resp: ListResponse = connection::request(socket_path, &Request::List)?;
    Ok(resp.agents)
}
