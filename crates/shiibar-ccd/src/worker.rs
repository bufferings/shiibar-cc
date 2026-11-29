//! Running slow work off the serial request flow (DESIGN.md §4.2
//! "processing order"): terminal operations, conversation index builds and
//! searches, and the doctor checks run on a blocking thread each, so `hook`,
//! `seen`, `subscribe` and the other state requests never wait on them.
//!
//! A panic on that thread is caught and returned as an error string, so a
//! failure in the transcript parsing or an `osascript` result handler ends
//! only its own request, never the daemon process or the state handling
//! (§8.69). The work never holds the `Core` lock, so a panic cannot poison
//! it. This relies on panics unwinding, which is the profile default (the
//! workspace sets no `panic = "abort"`).

use std::any::Any;

/// Run `work` on a blocking thread and return its result, or an error
/// describing a panic.
pub async fn run<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => Err(format!("internal error (panic): {}", panic_message(e.into_panic().as_ref()))),
        Err(e) => Err(format!("internal error: the work did not finish: {e}")),
    }
}

/// The message of a panic payload (`panic!` with a literal or a format).
fn panic_message(payload: &(dyn Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&'static str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s
    } else {
        "unknown panic payload"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_the_work_result() {
        assert_eq!(run(|| Ok::<_, String>(7)).await, Ok(7));
        assert_eq!(run(|| Err::<i32, _>("failed".to_string())).await, Err("failed".to_string()));
    }

    #[tokio::test]
    async fn a_panic_becomes_an_error_with_its_message() {
        let result = run(|| -> Result<(), String> { panic!("transcript parser failed") }).await;
        let error = result.unwrap_err();
        assert!(error.contains("transcript parser failed"), "{error}");

        let formatted = run(|| -> Result<(), String> { panic!("line {}", 42) }).await;
        assert!(formatted.unwrap_err().contains("line 42"));
    }
}
