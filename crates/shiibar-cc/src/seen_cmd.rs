//! `shiibar-cc seen <selector>` (DESIGN.md §4.2/§4.4): clear the unreviewed
//! flag for one agent. Same selector-resolution and exit-code contract as
//! `remove` (§4.4).

use crate::daemon;
use crate::exitcode;
use shiibar_cc_client::selector::{SelectError, Selector, resolve_selector};
use shiibar_cc_proto::{AckResponse, ListResponse, Request};
use std::path::{Path, PathBuf};

const PREFIX: &str = "shiibar-cc seen";

pub fn run_seen(socket_path: &Path, selector_arg: &str, cwd: PathBuf) -> (i32, Option<String>) {
    let selector = Selector::parse(selector_arg, cwd);

    let agents = match daemon::request::<ListResponse>(socket_path, &Request::List, PREFIX) {
        Ok(resp) => resp.agents,
        Err(f) => return (f.exit_code, Some(f.message)),
    };

    let target = match resolve_selector(&selector, &agents) {
        Ok(agent) => agent.target.clone(),
        Err(SelectError::NoMatch) => {
            return (
                exitcode::NOT_FOUND,
                Some("shiibar-cc seen: no agent matches the given selector".to_string()),
            );
        }
        Err(SelectError::Ambiguous(n)) => {
            return (
                exitcode::ERROR,
                Some(format!(
                    "shiibar-cc seen: selector matches {n} agents; use an exact target"
                )),
            );
        }
    };

    match daemon::request::<AckResponse>(socket_path, &Request::Seen { target }, PREFIX) {
        Ok(_) => (exitcode::OK, None),
        Err(f) => (f.exit_code, Some(f.message)),
    }
}
