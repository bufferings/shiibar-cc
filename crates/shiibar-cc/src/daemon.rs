//! Sending one request to the daemon and turning a failure into the exit
//! code and stderr every subcommand shares (DESIGN.md §4.4). Every command
//! but `setup` is a client of the daemon and cannot do anything without one, so a
//! failed connection is reported as the daemon not running.

use crate::exitcode;
use serde::de::DeserializeOwned;
use shiibar_cc_client::ClientError;
use shiibar_cc_proto::Request;
use std::path::Path;

/// stderr when the daemon cannot be reached (§4.4).
pub const DAEMON_NOT_RUNNING: &str = "shiibar-cc: the daemon isn't running; open Shiibar CC first";

/// The same text as `DAEMON_NOT_RUNNING`, as the hint of doctor's failed
/// daemon check.
pub const DAEMON_NOT_RUNNING_HINT: &str = "the daemon isn't running; open Shiibar CC first";

/// A command's failure: its exit code and stderr line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub exit_code: i32,
    pub message: String,
}

impl Failure {
    pub fn new(exit_code: i32, message: impl Into<String>) -> Self {
        Self {
            exit_code,
            message: message.into(),
        }
    }
}

/// One request and its decoded answer. A failed connection is
/// `DAEMON_NOT_RUNNING`; the daemon's `{"ok":false,"error":...}` is
/// `<prefix>: <error>`; anything else is `<prefix>: <client error>`. All
/// are exit 1.
pub fn request<T: DeserializeOwned>(socket_path: &Path, req: &Request, prefix: &str) -> Result<T, Failure> {
    shiibar_cc_client::connection::request(socket_path, req).map_err(|e| failure(prefix, e))
}

/// The exit-1 failure for a client error (see `request`).
pub fn failure(prefix: &str, error: ClientError) -> Failure {
    match error {
        ClientError::Connect(_) => Failure::new(exitcode::ERROR, DAEMON_NOT_RUNNING),
        ClientError::Daemon(message) => Failure::new(exitcode::ERROR, format!("{prefix}: {message}")),
        other => Failure::new(exitcode::ERROR, format!("{prefix}: {other}")),
    }
}
