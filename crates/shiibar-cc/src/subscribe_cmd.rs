//! `shiibar-cc subscribe` (DESIGN.md §4.4): stream the `subscribe` events
//! (§4.2) as line JSON to stdout, one event per line in the order received,
//! until the daemon closes the connection or stdout can't be written.

use crate::daemon::{self, Failure};
use crate::exitcode;
use shiibar_cc_client::connection::Subscription;
use shiibar_cc_proto::codec;
use std::io::Write;
use std::path::Path;

const PREFIX: &str = "shiibar-cc subscribe";

/// Writes each event to `out` and returns the exit code and stderr line.
/// Every way this ends is exit 1: the stream has no end of its own. A failed
/// connection is the daemon not running (§4.4). A stdout that can't be
/// written ends it without a message, since the reader that closed the pipe
/// (`| head`, for one) is gone and the reason is not an error to report.
pub fn run_subscribe(socket_path: &Path, mut out: impl Write) -> (i32, Option<String>) {
    let mut sub = match Subscription::open(socket_path) {
        Ok(s) => s,
        Err(e) => return report(daemon::failure(PREFIX, e)),
    };

    loop {
        match sub.next_event(None) {
            Ok(Some(event)) => {
                let line = codec::encode_line(&event).expect("SubscribeEvent always encodes");
                if out.write_all(line.as_bytes()).and_then(|()| out.flush()).is_err() {
                    return (exitcode::ERROR, None);
                }
            }
            Ok(None) => unreachable!("no deadline was set, so next_event never times out"),
            Err(e) => return report(daemon::failure(PREFIX, e)),
        }
    }
}

fn report(failure: Failure) -> (i32, Option<String>) {
    (failure.exit_code, Some(failure.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_daemon_it_is_exit_1_with_the_daemon_message() {
        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        let (code, message) = run_subscribe(&dir.path().join("no-such-socket"), &mut out);
        assert_eq!(code, exitcode::ERROR);
        assert_eq!(message.as_deref(), Some(daemon::DAEMON_NOT_RUNNING));
        assert!(out.is_empty());
    }
}
