//! The conversations requests inside the daemon (DESIGN.md §4.2, §4.6):
//! `conversations_search`, `conversations_show`, the `conversations_index`
//! stream, and the index warming.
//!
//! Every operation runs on its own blocking thread through `worker::run`,
//! so a panic in the transcript processing becomes the request's error (an
//! `error` line for the stream) instead of stopping the daemon (§8.69).
//!
//! One build at a time: every catch-up takes the `<DB path>.lock` flock
//! (`lock`). An `index` request that finds a build running waits and relays
//! that build's progress as its own stream; a search waits for the running
//! build and then catches up itself, so it never answers from a partial
//! index (§4.6).
//!
//! Every catch-up hands the indexed conversations back, so the daemon can
//! drop the stars and archives of conversations that left the index (§4.6):
//! `search` and `catch_up` return them to the caller, and an `index`
//! stream (including the warming) passes them to the catch-up observer.

use super::{Deps, IndexedSession, ProgressEvent, SearchError, db};
use crate::logging::Logger;
use crate::reconcile::Sleeper;
use crate::{log_error, log_info, worker};
use shiibar_cc_proto::{ConversationDetail, ConversationMessage, ConversationSummary, IndexEvent};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, mpsc};

/// §9: the warming runs once after the daemon starts, then this long after
/// the previous warming finished.
pub const WARMING_INTERVAL: Duration = Duration::from_secs(10 * 60);

pub use shiibar_cc_proto::QUERY_TOO_SHORT_ERROR as QUERY_TOO_SHORT_MESSAGE;

/// Called with the indexed conversations after an `index` catch-up
/// succeeds.
pub type CatchUpObserver = Arc<dyn Fn(Vec<IndexedSession>) + Send + Sync>;

pub struct ConversationsService {
    deps: Arc<Deps>,
    logger: Logger,
    observer: OnceLock<CatchUpObserver>,
}

impl ConversationsService {
    pub fn new(deps: Deps, logger: Logger) -> Arc<Self> {
        Arc::new(Self {
            deps: Arc::new(deps),
            logger,
            observer: OnceLock::new(),
        })
    }

    /// Set the observer of the `index` catch-ups. Only the first call takes
    /// effect.
    pub fn set_catch_up_observer(&self, observer: CatchUpObserver) {
        let _ = self.observer.set(observer);
    }

    /// `conversations_search`: catch up, then search (§4.6). Also returns
    /// every indexed conversation after the catch-up.
    pub async fn search(
        &self,
        query: String,
    ) -> Result<(Vec<ConversationSummary>, Vec<IndexedSession>), String> {
        let deps = self.deps.clone();
        worker::run(move || match super::run_search_with_sessions(&deps, Some(&query), &mut || {}) {
            Ok((rows, sessions)) => Ok((rows.into_iter().map(summary).collect(), sessions)),
            Err(SearchError::QueryTooShort) => Err(QUERY_TOO_SHORT_MESSAGE.to_string()),
            Err(SearchError::Other(e)) => Err(e.to_string()),
        })
        .await
    }

    /// The catch-up of `conversations_search` without a query (§4.2: the
    /// mark requests run it before they judge a session id).
    pub async fn catch_up(&self) -> Result<Vec<IndexedSession>, String> {
        let deps = self.deps.clone();
        worker::run(move || super::run_catch_up(&deps).map_err(|e| e.to_string())).await
    }

    /// `conversations_show`: read one conversation from the index, without
    /// a catch-up. `Ok(None)` when the session id is not in the index.
    pub async fn show(&self, session_id: String) -> Result<Option<ConversationDetail>, String> {
        let deps = self.deps.clone();
        worker::run(move || {
            super::run_show(&deps, &session_id)
                .map(|found| found.map(detail))
                .map_err(|e| e.to_string())
        })
        .await
    }

    /// `conversations_index`: start a catch-up (or wait for the running
    /// build, relaying its progress) and stream its events. The last event
    /// is `done` or `error`; the channel closes after it.
    pub fn index(&self) -> mpsc::UnboundedReceiver<IndexEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        let deps = self.deps.clone();
        let progress = tx.clone();
        let observer = self.observer.get().cloned();
        tokio::spawn(async move {
            let result = worker::run(move || {
                // `run_index_with_sessions` emits `done` itself before it
                // returns Ok.
                super::run_index_with_sessions(&deps, &mut |event| {
                    let _ = progress.send(index_event(event));
                })
                .map_err(|e| e.to_string())
            })
            .await;
            match result {
                Ok(sessions) => {
                    if let Some(observer) = observer {
                        observer(sessions);
                    }
                }
                Err(message) => {
                    let _ = tx.send(IndexEvent::Error { message });
                }
            }
        });
        rx
    }

    /// Start the warming (§4.6, §9): an incremental catch-up right after
    /// the daemon starts and then every `WARMING_INTERVAL`, so the catch-up
    /// a search runs stays small. A failed warming is only logged.
    pub fn start_warming(self: &Arc<Self>, sleeper: Arc<dyn Sleeper>, shutdown: Arc<Notify>) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                this.warm().await;
                tokio::select! {
                    _ = shutdown.notified() => return,
                    _ = sleeper.sleep(WARMING_INTERVAL) => {}
                }
            }
        });
    }

    async fn warm(&self) {
        let mut events = self.index();
        while let Some(event) = events.recv().await {
            match event {
                IndexEvent::Done { indexed, removed } => {
                    log_info!(self.logger, "conversations index warmed (indexed={indexed} removed={removed})");
                }
                IndexEvent::Error { message } => {
                    log_error!(self.logger, "conversations index warming failed: {message}");
                }
                IndexEvent::Start { .. } | IndexEvent::Progress { .. } => {}
            }
        }
    }
}

fn index_event(event: ProgressEvent) -> IndexEvent {
    match event {
        ProgressEvent::Start { total, full_build } => IndexEvent::Start { total, full_build },
        ProgressEvent::Progress { done, total } => IndexEvent::Progress { done, total },
        ProgressEvent::Done { indexed, removed } => IndexEvent::Done { indexed, removed },
    }
}

fn summary(row: db::ConversationRow) -> ConversationSummary {
    ConversationSummary {
        session_id: row.session_id,
        cwd: row.cwd,
        title: row.title,
        updated_at: row.updated_at,
        live: row.live,
        last_prompt: row.last_prompt,
    }
}

fn detail(result: db::ShowResult) -> ConversationDetail {
    ConversationDetail {
        session_id: result.session_id,
        cwd: result.cwd,
        title: result.title,
        updated_at: result.updated_at,
        messages: result
            .messages
            .into_iter()
            .map(|m| ConversationMessage {
                seq: m.seq,
                role: m.role,
                text: m.text,
            })
            .collect(),
    }
}
