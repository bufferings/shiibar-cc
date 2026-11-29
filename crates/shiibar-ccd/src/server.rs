//! Unix socket server: startup sequence (stale-socket / dup-instance
//! detection, §4.2 Operations), the accept loop, and per-connection request
//! handling (§4.2 Protocol contract).
//!
//! Processing order (§4.2): the state requests take the `Core` lock and are
//! applied one at a time. The slow requests — the terminal operations, the
//! conversations index and search, doctor — run on a worker thread each
//! (`worker::run`) without the lock, so they never hold up `hook`, `seen` or
//! `subscribe`; only what they change in the state (the `seen` after a
//! successful `focus`) goes back through the lock.

use crate::conversations::service::{ConversationsService, QUERY_TOO_SHORT_MESSAGE};
use crate::core::{BroadcastEvent, Core, SWEEP_INTERVAL_SECS, is_excluded};
use crate::doctor::DoctorEnv;
use crate::logging::Logger;
use crate::paths::StateDir;
use crate::reconcile::Reconciler;
use crate::terminal::AppleScriptRunner;
use crate::{log_error, log_info, operations, worker};
use shiibar_cc_proto::{
    AckResponse, ConversationsSearchResponse, ConversationsShowResponse, DoctorResponse, ErrorResponse,
    FocusOutcome, FocusResponse, FocusedResponse, IndexEvent, MarksResponse,
    ReconcileResponse, Request, ResumeOutcome, ResumeResponse, SubscribeEvent, codec,
};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Notify;

/// A live daemon already owns the socket (§4.2 Operations: startup sequence).
#[derive(Debug)]
pub struct AlreadyRunning;

impl std::fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "shiibar-ccd is already running (existing daemon responded)")
    }
}

impl std::error::Error for AlreadyRunning {}

const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// Startup sequence (§4.2): if the socket path exists, probe it. A real
/// response means another daemon is live -> refuse to start. No response
/// (connect failure or timeout) means it's a stale file from a crashed
/// daemon -> unlink and bind fresh.
pub async fn bind(state_dir: &StateDir) -> anyhow::Result<UnixListener> {
    state_dir.ensure()?;
    let sock_path = state_dir.socket();

    if sock_path.exists() {
        if probe_existing(&sock_path).await {
            return Err(AlreadyRunning.into());
        }
        std::fs::remove_file(&sock_path)?;
    }

    let listener = UnixListener::bind(&sock_path)?;
    Ok(listener)
}

async fn probe_existing(sock_path: &Path) -> bool {
    let Ok(Ok(mut stream)) = tokio::time::timeout(PROBE_TIMEOUT, UnixStream::connect(sock_path)).await
    else {
        return false;
    };
    if stream.write_all(b"{\"cmd\":\"info\"}\n").await.is_err() {
        return false;
    }
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    matches!(
        tokio::time::timeout(PROBE_TIMEOUT, reader.read_line(&mut line)).await,
        Ok(Ok(n)) if n > 0
    )
}

/// Run the stale-entry sweep every `SWEEP_INTERVAL_SECS` (§9) until shutdown.
/// Callers should also sweep once explicitly at startup (§4.2).
pub async fn run_sweep_loop(core: Arc<Mutex<Core>>, shutdown: Arc<Notify>) {
    let mut interval = tokio::time::interval(Duration::from_secs(SWEEP_INTERVAL_SECS));
    loop {
        tokio::select! {
            _ = shutdown.notified() => return,
            _ = interval.tick() => {
                core.lock().expect("core mutex poisoned").sweep_stale();
            }
        }
    }
}

/// What the requests other than the state requests run on. Every outward
/// dependency is injected, so tests never run the real `osascript`, never
/// read the real `~/.claude`, and never open the real index.
pub struct Services {
    pub reconciler: Arc<Reconciler>,
    /// The AppleScript runner of the terminal operations and the doctor's
    /// TCC probes.
    pub terminal: Arc<dyn AppleScriptRunner + Send + Sync>,
    pub conversations: Arc<ConversationsService>,
    pub doctor: Arc<DoctorEnv>,
    pub logger: Logger,
}

/// Accept loop. Returns once `shutdown` is notified (by a `shutdown`
/// request) and unlinks the socket file on the way out.
pub async fn serve(
    listener: UnixListener,
    core: Arc<Mutex<Core>>,
    services: Arc<Services>,
    shutdown: Arc<Notify>,
    sock_path: std::path::PathBuf,
) {
    observe_catch_ups(&services.conversations, core.clone());
    loop {
        tokio::select! {
            _ = shutdown.notified() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _addr)) => {
                        let core = core.clone();
                        let services = services.clone();
                        let shutdown = shutdown.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, core, services, shutdown).await;
                        });
                    }
                    Err(_) => continue,
                }
            }
        }
    }
    let _ = std::fs::remove_file(&sock_path);
}

/// Apply every `conversations_index` catch-up, the warming included, to
/// the marks (§4.2: drop the conversations that left the index, release
/// the live ones from the archive). Only the first call takes effect.
pub fn observe_catch_ups(conversations: &ConversationsService, core: Arc<Mutex<Core>>) {
    conversations.set_catch_up_observer(Arc::new(move |sessions| {
        core.lock().expect("core mutex poisoned").apply_catch_up(&sessions);
    }));
}

/// The answer to a mark request that ran a catch-up first (§4.2).
fn mark_answer(
    logger: &Logger,
    what: &str,
    result: Result<Result<(), crate::marks::MarkError>, String>,
) -> Result<AckResponse, ErrorResponse> {
    match result {
        Ok(Ok(())) => Ok(AckResponse::default()),
        Ok(Err(reason)) => {
            log_info!(logger, "{what} rejected: {}", reason.as_str());
            Err(ErrorResponse::new(reason.as_str()))
        }
        Err(error) => {
            log_error!(logger, "{what} failed: {error}");
            Err(ErrorResponse::new(error))
        }
    }
}

async fn handle_connection(
    stream: UnixStream,
    core: Arc<Mutex<Core>>,
    services: Arc<Services>,
    shutdown: Arc<Notify>,
) {
    let reconciler = &services.reconciler;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    let n = match reader.read_line(&mut line).await {
        Ok(n) => n,
        Err(_) => return,
    };
    if n == 0 {
        // Peer connected and closed without sending anything: nothing to do.
        return;
    }

    let request: Request = match codec::decode_line(&line) {
        Ok(r) => r,
        Err(e) => {
            let resp = ErrorResponse::new(format!("invalid request: {e}"));
            if let Ok(out) = codec::encode_line(&resp) {
                let _ = write_half.write_all(out.as_bytes()).await;
            }
            return;
        }
    };

    match request {
        Request::Hook(hook) => {
            // No response (§4.2): the hook writes one line and closes.
            core.lock().expect("core mutex poisoned").handle_hook(hook);
        }
        Request::List => {
            // Held until the startup reconcile has been applied (§4.2).
            reconciler.wait_startup_hold().await;
            let resp = core.lock().expect("core mutex poisoned").handle_list();
            respond(&mut write_half, &resp).await;
        }
        Request::Info => {
            let resp = core.lock().expect("core mutex poisoned").handle_info();
            respond(&mut write_half, &resp).await;
        }
        Request::Remove { target } => {
            core.lock().expect("core mutex poisoned").handle_remove(&target);
            respond(&mut write_half, &AckResponse::default()).await;
        }
        Request::Seen { target } => {
            core.lock().expect("core mutex poisoned").handle_seen(&target);
            respond(&mut write_half, &AckResponse::default()).await;
        }
        Request::Shutdown => {
            respond(&mut write_half, &AckResponse::default()).await;
            shutdown.notify_waiters();
        }
        Request::Subscribe { exclude_pid } => {
            handle_subscribe(reader, write_half, core, reconciler.clone(), shutdown, exclude_pid).await;
        }
        Request::Reconcile => {
            // Answered after the first round that starts after this
            // request has been applied (§4.2).
            match reconciler.request().await {
                Some(status) => respond(&mut write_half, &ReconcileResponse::new(status)).await,
                None => {
                    respond(&mut write_half, &ErrorResponse::new("reconcile round did not complete")).await
                }
            }
        }
        Request::Focus { target } => {
            let runner = services.terminal.clone();
            let focus_target = target.clone();
            match worker::run(move || operations::focus_target(&focus_target, runner.as_ref())).await {
                Ok(outcome) => {
                    // The jump is done; clear the unreviewed flag before
                    // answering, so the answer means both happened (§4.2).
                    if outcome == FocusOutcome::Focused {
                        core.lock().expect("core mutex poisoned").handle_seen(&target);
                    }
                    let resp = FocusResponse {
                        ok: true,
                        focus: outcome,
                        message: operations::focus_message(outcome),
                    };
                    respond(&mut write_half, &resp).await;
                }
                Err(error) => {
                    log_error!(services.logger, "focus {target} failed: {error}");
                    respond(&mut write_half, &ErrorResponse::new(error)).await;
                }
            }
        }
        Request::Focused => {
            let runner = services.terminal.clone();
            match worker::run(move || operations::focused_target(runner.as_ref())).await {
                Ok(focused) => {
                    let resp = FocusedResponse {
                        ok: true,
                        target: focused.target,
                        permission_denied: focused.permission_denied,
                    };
                    respond(&mut write_half, &resp).await;
                }
                Err(error) => {
                    log_error!(services.logger, "focused failed: {error}");
                    respond(&mut write_half, &ErrorResponse::new(error)).await;
                }
            }
        }
        Request::OpenResumeWindow {
            cwd,
            session_id,
            terminal,
            fork,
        } => {
            let runner = services.terminal.clone();
            let result = worker::run(move || {
                operations::open_resume_window(&cwd, &session_id, terminal, fork, runner.as_ref())
            })
            .await;
            match result {
                Ok(outcome) => {
                    let message = (outcome == ResumeOutcome::PermissionDenied)
                        .then(|| operations::PERMISSION_DENIED_MESSAGE.to_string());
                    let resp = ResumeResponse {
                        ok: true,
                        resume: outcome,
                        message,
                    };
                    respond(&mut write_half, &resp).await;
                }
                Err(error) => {
                    log_error!(services.logger, "open_resume_window failed: {error}");
                    respond(&mut write_half, &ErrorResponse::new(error)).await;
                }
            }
        }
        Request::Doctor => {
            let info = core.lock().expect("core mutex poisoned").handle_info();
            let runner = services.terminal.clone();
            let env = services.doctor.clone();
            match worker::run(move || Ok(crate::doctor::run(&env, &info, runner.as_ref()))).await {
                Ok(checks) => respond(&mut write_half, &DoctorResponse { ok: true, checks }).await,
                Err(error) => {
                    log_error!(services.logger, "doctor failed: {error}");
                    respond(&mut write_half, &ErrorResponse::new(error)).await;
                }
            }
        }
        Request::ConversationsSearch { query } => match services.conversations.search(query).await {
            Ok((conversations, sessions)) => {
                // Apply the catch-up to the marks before answering (§4.2).
                core.lock().expect("core mutex poisoned").apply_catch_up(&sessions);
                respond(&mut write_half, &ConversationsSearchResponse { ok: true, conversations }).await
            }
            Err(error) => {
                // A query without a valid term is the user's input, not a
                // failure of the daemon.
                if error == QUERY_TOO_SHORT_MESSAGE {
                    log_info!(services.logger, "conversations search rejected: {error}");
                } else {
                    log_error!(services.logger, "conversations search failed: {error}");
                }
                respond(&mut write_half, &ErrorResponse::new(error)).await;
            }
        },
        Request::ConversationsShow { session_id } => match services.conversations.show(session_id).await {
            Ok(conversation) => {
                respond(&mut write_half, &ConversationsShowResponse { ok: true, conversation }).await
            }
            Err(error) => {
                log_error!(services.logger, "conversations show failed: {error}");
                respond(&mut write_half, &ErrorResponse::new(error)).await;
            }
        },
        Request::Marks => {
            let marks = core.lock().expect("core mutex poisoned").marks();
            respond(&mut write_half, &MarksResponse { ok: true, marks }).await;
        }
        Request::Star { session_id, position } => {
            let result = services.conversations.catch_up().await.map(|sessions| {
                core.lock()
                    .expect("core mutex poisoned")
                    .handle_star(&session_id, position.as_ref(), &sessions)
            });
            match mark_answer(&services.logger, "star", result) {
                Ok(ack) => respond(&mut write_half, &ack).await,
                Err(error) => respond(&mut write_half, &error).await,
            }
        }
        Request::Unstar { session_id } => {
            core.lock().expect("core mutex poisoned").handle_unstar(&session_id);
            respond(&mut write_half, &AckResponse::default()).await;
        }
        Request::Archive { session_id } => {
            let result = services.conversations.catch_up().await.map(|sessions| {
                core.lock().expect("core mutex poisoned").handle_archive(&session_id, &sessions)
            });
            match mark_answer(&services.logger, "archive", result) {
                Ok(ack) => respond(&mut write_half, &ack).await,
                Err(error) => respond(&mut write_half, &error).await,
            }
        }
        Request::Unarchive { session_id } => {
            core.lock().expect("core mutex poisoned").handle_unarchive(&session_id);
            respond(&mut write_half, &AckResponse::default()).await;
        }
        Request::ConversationsIndex => {
            // Stream every event; the connection closes after `done` or
            // `error`. A client that goes away does not stop the build: the
            // index stays consistent and the next catch-up reuses it.
            let mut events = services.conversations.index();
            let mut client_open = true;
            while let Some(event) = events.recv().await {
                if let IndexEvent::Error { message } = &event {
                    log_error!(services.logger, "conversations index failed: {message}");
                }
                if client_open {
                    client_open = write_line(&mut write_half, &event).await;
                }
            }
        }
    }
}

async fn write_line<T: serde::Serialize>(write_half: &mut tokio::net::unix::OwnedWriteHalf, value: &T) -> bool {
    match codec::encode_line(value) {
        Ok(out) => write_half.write_all(out.as_bytes()).await.is_ok(),
        Err(_) => false,
    }
}

async fn respond<T: serde::Serialize>(write_half: &mut tokio::net::unix::OwnedWriteHalf, resp: &T) {
    if let Ok(out) = codec::encode_line(resp) {
        let _ = write_half.write_all(out.as_bytes()).await;
    }
}

async fn handle_subscribe(
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
    core: Arc<Mutex<Core>>,
    reconciler: Arc<Reconciler>,
    shutdown: Arc<Notify>,
    exclude_pid: Option<u32>,
) {
    // The snapshot waits for the startup reconcile to be applied (§4.2), so
    // sessions that started waiting while no app was running are part of
    // the app's notification baseline.
    reconciler.wait_startup_hold().await;
    // Subscribe to live updates *before* reading the snapshot, so nothing
    // that lands between the two is missed (§4.2).
    let (snapshot, reconcile, marks, mut rx) = {
        let core = core.lock().expect("core mutex poisoned");
        (core.snapshot(exclude_pid), core.reconcile_status(), core.marks(), core.events_tx.subscribe())
    };

    let snapshot_event = SubscribeEvent::Snapshot {
        agents: snapshot,
        reconcile,
        marks,
    };
    if !write_event(&mut write_half, &snapshot_event).await {
        return;
    }

    let mut discard = String::new();
    loop {
        tokio::select! {
            _ = shutdown.notified() => return,
            recv = rx.recv() => {
                match recv {
                    // The entry `exclude_pid` names is left out of this
                    // connection's agent events, judged by the entry's pid
                    // when the event was sent (§4.2 `subscribe`). The
                    // reconcile status and the marks are always sent.
                    Ok(BroadcastEvent::StatusChanged { pid, .. } | BroadcastEvent::AgentRemoved { pid, .. })
                        if is_excluded(exclude_pid, pid) => {}
                    Ok(BroadcastEvent::StatusChanged { agent, .. }) => {
                        if !write_event(&mut write_half, &SubscribeEvent::StatusChanged { agent }).await {
                            return;
                        }
                    }
                    Ok(BroadcastEvent::AgentRemoved { target, reason, to, .. }) => {
                        if !write_event(&mut write_half, &SubscribeEvent::AgentRemoved { target, reason, to }).await {
                            return;
                        }
                    }
                    Ok(BroadcastEvent::ReconcileStatus(reconcile)) => {
                        if !write_event(&mut write_half, &SubscribeEvent::ReconcileStatus { reconcile }).await {
                            return;
                        }
                    }
                    Ok(BroadcastEvent::MarksChanged(marks)) => {
                        let event = SubscribeEvent::MarksChanged { starred: marks.starred, archived: marks.archived };
                        if !write_event(&mut write_half, &event).await {
                            return;
                        }
                    }
                    // Slow subscriber: bounded channel overflowed (§4.2).
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
            read = reader.read_line(&mut discard) => {
                match read {
                    Ok(0) | Err(_) => return, // peer disconnected
                    Ok(_) => { discard.clear(); } // subscribe connections are push-only; ignore stray input
                }
            }
        }
    }
}

async fn write_event(write_half: &mut tokio::net::unix::OwnedWriteHalf, event: &SubscribeEvent) -> bool {
    match codec::encode_line(event) {
        Ok(out) => write_half.write_all(out.as_bytes()).await.is_ok(),
        Err(_) => false,
    }
}
