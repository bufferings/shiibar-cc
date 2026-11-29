//! shiibar-cc-hook: the executable `plugin/hooks/report.sh` runs for every
//! hook event (DESIGN.md §4.1).
//!
//! **Promise**: for any input and any failure (no argument, stdin that is
//! not JSON, no daemon, a connect + write over 1 second, a failed ancestor
//! walk, a panic), exit 0 and write nothing to stdout or stderr. A panic is
//! caught here, with its message silenced, rather than aborting the process.
//! The work itself is in the library (`shiibar_cc_hook`), which the tests
//! drive with injected environment, walk, clock and socket.

fn main() {
    // An empty panic hook keeps a panic's message off stderr; `guarded`
    // turns the panic itself into a normal return.
    std::panic::set_hook(Box::new(|_| {}));
    shiibar_cc_hook::guarded(|| {
        let event = std::env::args().nth(1);
        let socket = shiibar_cc_hook::socket_path(|name| std::env::var_os(name));
        shiibar_cc_hook::run(
            event.as_deref(),
            std::io::stdin().lock(),
            |name| std::env::var(name).ok(),
            shiibar_cc_hook::resolve_controlling_process,
            shiibar_cc_hook::now_epoch_secs(),
            |line| shiibar_cc_hook::send_with_timeout(line, socket, shiibar_cc_hook::SEND_TIMEOUT),
        );
    });
    std::process::exit(0);
}
