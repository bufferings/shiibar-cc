//! Shared daemon state: the agent table, session history, and the request
//! handlers that mutate them (§4.2). Deliberately synchronous/lock-free by
//! itself — `server.rs` wraps one `Core` in a `std::sync::Mutex` so
//! connections process in accept/receive order (§4.2 Protocol contract).

use crate::clock::Clock;
use crate::merge;
use crate::state::{self, AgentEntry};
use crate::transitions::{self, Outcome};
use crate::{log_debug, log_info};
use crate::logging::Logger;
use crate::paths::StateDir;
use crate::gather::GatherResult;
use crate::report::{self, HookDecision, ReportPayload};
use crate::conversations::IndexedSession;
use crate::marks::{self, MarkError};
use shiibar_cc_proto::{
    Agent, HookEvent, HookRequest, InfoResponse, ListResponse, Marks, ReconcileSession, ReconcileStatus,
    RemovalReason, StarEdge, StarPosition,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

/// Stale-entry threshold (§9): 24h since `last_seen`.
pub const STALE_THRESHOLD_SECS: i64 = 24 * 60 * 60;
/// Sweep period (§9): 60s, plus once at startup (driven by `server.rs`).
pub const SWEEP_INTERVAL_SECS: u64 = 60;
/// Broadcast channel capacity. An implementation detail, not a protocol
/// contract (§4.2): a lagging subscriber is disconnected, not queued
/// forever.
pub const BROADCAST_CAPACITY: usize = 1024;

/// The live-update kinds pushed to subscribers after their initial
/// snapshot (§4.2). `Snapshot` itself isn't part of this: it's built fresh
/// per new subscriber from the current table, not broadcast.
#[derive(Debug, Clone, PartialEq)]
pub enum BroadcastEvent {
    /// `pid` is the entry's pid when the event is sent (`None` while it is
    /// unknown — §3.6). It is not on the wire (§4.2): the subscribe
    /// connection uses it only to leave out the entry its `exclude_pid`
    /// names.
    StatusChanged { agent: Agent, pid: Option<u32> },
    /// `to` is the new target, set only for `RemovalReason::Rekey` (§4.2).
    /// `pid` is the removed (or rekeyed) entry's pid, as for
    /// `StatusChanged`.
    AgentRemoved {
        target: String,
        reason: RemovalReason,
        to: Option<String>,
        pid: Option<u32>,
    },
    /// A reconcile round's outcome changed (§4.2 `reconcile_status`).
    ReconcileStatus(ReconcileStatus),
    /// The starred or archived list changed (§4.2 `marks_changed`).
    MarksChanged(Marks),
}

/// Whether a subscribe connection with `exclude_pid` leaves out the entry
/// whose pid is `entry_pid` (§4.2 `subscribe`): only when both are known
/// and equal. An entry with an unknown pid (just after the daemon starts —
/// §3.6) is never left out, and a connection without `exclude_pid` leaves
/// out nothing.
pub fn is_excluded(exclude_pid: Option<u32>, entry_pid: Option<u32>) -> bool {
    exclude_pid.is_some() && entry_pid == exclude_pid
}

pub struct Core {
    pub agents: Vec<AgentEntry>,
    clock: Arc<dyn Clock>,
    state_path: PathBuf,
    logger: Logger,
    pub events_tx: broadcast::Sender<BroadcastEvent>,
    started_at: i64,
    last_report_at: Option<i64>,
    /// The last completed reconcile round's result (§4.2 "reconcile
    /// status"). In memory only: `None` until a round completes after
    /// startup.
    reconcile_status: Option<ReconcileStatus>,
    /// The starred and archived lists (§4.2), persisted to `marks_path`.
    marks: Marks,
    marks_path: PathBuf,
}

impl Core {
    pub fn load(
        state_dir: &StateDir,
        clock: Arc<dyn Clock>,
        logger: Logger,
        events_tx: broadcast::Sender<BroadcastEvent>,
    ) -> anyhow::Result<Self> {
        let agents = state::load(&state_dir.state_json())?;
        let started_at = clock.now();
        let marks_path = state_dir.conversation_marks();
        let marks = match marks::load(&marks_path) {
            marks::Loaded::Missing => Marks::default(),
            marks::Loaded::Read(marks) => marks,
            marks::Loaded::Invalid(reason) => {
                // Both lists start empty; the next change overwrites the
                // file (§4.2).
                logger.error(format_args!(
                    "ignored {}: {reason}",
                    marks_path.display()
                ));
                Marks::default()
            }
        };
        Ok(Self {
            agents,
            clock,
            state_path: state_dir.state_json(),
            logger,
            events_tx,
            started_at,
            last_report_at: None,
            reconcile_status: None,
            marks,
            marks_path,
        })
    }

    fn find(&self, target: &str) -> Option<usize> {
        merge::find_by_target(&self.agents, target)
    }

    /// Persist state.json, logging (rather than propagating) on failure.
    /// Every mutating handler below is synchronous and infallible from the
    /// caller's point of view by design: `server.rs` needs to be able to
    /// drop the `std::sync::MutexGuard` before any `.await`, so handlers
    /// don't return `Result` (a `MutexGuard` briefly outliving an `Err`
    /// branch is exactly the shape that trips the `Future: Send` check for
    /// `tokio::spawn`).
    fn persist_state(&self) {
        if let Err(e) = state::save(&self.state_path, &self.agents) {
            self.logger.error(format_args!("failed to persist state.json: {e}"));
        }
    }

    /// Handle `{"cmd":"hook",...}` (§4.1/§4.2). No response.
    ///
    /// The daemon's `last_report_at` (`info`) is bumped for every hook
    /// request as it arrives, including one the daemon then does nothing
    /// with (a non-interactive session, a session with no terminal, a hook
    /// JSON without `session_id`): it is the diagnostic that hooks reach the
    /// daemon at all (§3.6/§4.4).
    pub fn handle_hook(&mut self, hook: HookRequest) {
        self.last_report_at = Some(self.clock.now());
        log_debug!(
            self.logger,
            "hook event={:?} pid={:?} tty={:?}",
            hook.event,
            hook.pid,
            hook.tty
        );
        match report::decide(&hook) {
            HookDecision::Apply(payload) => self.handle_report(payload),
            HookDecision::NonInteractive => log_debug!(
                self.logger,
                "ignored hook event={:?}: non-interactive session",
                hook.event
            ),
            HookDecision::NoTerminal => log_debug!(
                self.logger,
                "ignored hook event={:?}: no controlling terminal",
                hook.event
            ),
            HookDecision::Invalid(e) => log_debug!(
                self.logger,
                "ignored hook event={:?}: {e}",
                hook.event
            ),
        }
    }

    /// Apply one report built from a hook request (§3.4/§3.6).
    ///
    /// A report without a target is only built for SessionEnd
    /// (`report::build_report`); any other targetless report changes
    /// nothing, not even `last_report_at`.
    pub fn handle_report(&mut self, payload: ReportPayload) {
        if payload.target.is_none() && payload.event != HookEvent::SessionEnd {
            log_debug!(
                self.logger,
                "ignored targetless report event={:?} session_id={}",
                payload.event,
                payload.session_id
            );
            return;
        }
        let now = self.clock.now();
        self.last_report_at = Some(now);
        let Some(target) = payload.target.clone() else {
            self.remove_by_session_id(&payload.session_id);
            return;
        };
        log_debug!(
            self.logger,
            "report target={} event={:?}",
            target,
            payload.event
        );

        // The entry this report applies to: same target, else same pid
        // (whose target the report never changes), else unregistered
        // (§3.6 "merging by pid").
        let idx = merge::resolve_entry(&self.agents, &target, payload.pid);
        if let Some(i) = idx
            && merge::is_nested_session_report(&self.agents[i], &payload)
        {
            // A nested session's report leaves the entry untouched: no
            // last_seen / last_report_at bump, no deletion on SessionEnd,
            // nothing persisted or broadcast (§3.6 "nested sessions").
            log_debug!(
                self.logger,
                "ignored nested-session report target={} entry={} session_id={}",
                target,
                self.agents[i].target,
                payload.session_id
            );
            return;
        }
        let existing = idx.map(|i| &self.agents[i]);
        let outcome = transitions::apply_report(existing, &payload, now);

        match outcome {
            Outcome::Ignored => {}
            Outcome::Removed { previous } => {
                log_info!(
                    self.logger,
                    "removed target={} (SessionEnd, was {:?})",
                    previous.target,
                    previous.status
                );
                self.agents.remove(idx.expect("Removed implies an existing entry"));
                self.persist_state();
                let _ = self.events_tx.send(BroadcastEvent::AgentRemoved {
                    target: previous.target,
                    pid: previous.pid,
                    reason: RemovalReason::SessionEnd,
                    to: None,
                });
            }
            Outcome::Updated { mut entry, previous } => {
                if payload.pid.is_some() {
                    entry.pid = payload.pid;
                }
                let should_broadcast = match &previous {
                    None => true,
                    Some(prev) => entry.observably_differs_from(prev),
                };
                match &previous {
                    None => log_info!(
                        self.logger,
                        "registered target={} status={:?}",
                        entry.target,
                        entry.status
                    ),
                    Some(prev) if prev.status != entry.status => log_info!(
                        self.logger,
                        "transition target={} {:?} -> {:?}",
                        entry.target,
                        prev.status,
                        entry.status
                    ),
                    Some(_) => {}
                }

                let new_session_id = previous
                    .as_ref()
                    .is_none_or(|prev| prev.session_id != entry.session_id)
                    .then(|| entry.session_id.clone());
                match idx {
                    Some(i) => self.agents[i] = entry.clone(),
                    None => self.agents.push(entry.clone()),
                }
                self.persist_state();
                if should_broadcast {
                    let _ = self
                        .events_tx
                        .send(BroadcastEvent::StatusChanged {
                agent: entry.to_wire(),
                pid: entry.pid,
            });
                }
                if let Some(session_id) = new_session_id {
                    self.unarchive_live_sessions(&[session_id]);
                }
            }
        }
    }

    /// A SessionEnd report without a target: closing a terminal window
    /// detaches the `claude` process from its terminal before its SessionEnd
    /// hook runs, so the hook's ancestor walk found neither a pid nor a tty
    /// and no target can be derived (§4.1). Remove every entry with this `session_id` (normally one,
    /// whatever its target kind, including one rekeyed by reconcile or
    /// restored from state.json with an unknown pid), as an ordinary
    /// SessionEnd would. Matching is by `session_id` only, so the
    /// nested-session rule (§3.6) is not needed: a nested session's
    /// SessionEnd carries its own `session_id` and cannot match the parent.
    /// No match: nothing changes and nothing is broadcast.
    fn remove_by_session_id(&mut self, session_id: &str) {
        let (removed, kept): (Vec<AgentEntry>, Vec<AgentEntry>) = std::mem::take(&mut self.agents)
            .into_iter()
            .partition(|a| a.session_id == session_id);
        self.agents = kept;
        if removed.is_empty() {
            log_debug!(
                self.logger,
                "targetless SessionEnd session_id={session_id} matched no entry"
            );
            return;
        }
        self.persist_state();
        for entry in removed {
            log_info!(
                self.logger,
                "removed target={} (SessionEnd without target, session_id={}, was {:?})",
                entry.target,
                session_id,
                entry.status
            );
            let _ = self.events_tx.send(BroadcastEvent::AgentRemoved {
                target: entry.target,
                pid: entry.pid,
                reason: RemovalReason::SessionEnd,
                to: None,
            });
        }
    }

    /// Handle `{"cmd":"seen","target":...}` (§3.1 last row, §4.2).
    pub fn handle_seen(&mut self, target: &str) {
        let now = self.clock.now();
        let idx = self.find(target);
        let existing = idx.map(|i| &self.agents[i]);
        if let Outcome::Updated { entry, previous } = transitions::apply_seen(existing, now) {
            log_info!(
                self.logger,
                "transition target={} {:?} -> {:?} (seen)",
                entry.target,
                previous.map(|p| p.status),
                entry.status
            );
            self.agents[idx.expect("Updated implies an existing entry for seen")] = entry.clone();
            self.persist_state();
            let _ = self
                .events_tx
                .send(BroadcastEvent::StatusChanged {
                agent: entry.to_wire(),
                pid: entry.pid,
            });
        }
    }

    /// Handle `{"cmd":"remove","target":...}` (§3.2, §4.4). Always ok, even
    /// for an unregistered target.
    pub fn handle_remove(&mut self, target: &str) {
        if let Some(idx) = self.find(target) {
            let removed = self.agents.remove(idx);
            log_info!(self.logger, "removed target={} (manual remove)", removed.target);
            self.persist_state();
            let _ = self.events_tx.send(BroadcastEvent::AgentRemoved {
                target: removed.target,
                pid: removed.pid,
                reason: RemovalReason::Remove,
                to: None,
            });
        }
    }

    /// Apply one reconcile live list (§3.5). `sessions` is the gather's live
    /// list from `claude agents` (already translated to shiibar's status
    /// vocabulary and given targets, §3.5); `complete` says whether every
    /// terminal scan the gather attempted was trustworthy enough to prune
    /// from (§7-1: a partial or failed scan must never be treated as "this
    /// session is gone").
    ///
    /// Application order (§3.6 "merging by pid"), so that the result does not
    /// depend on the order of `sessions`:
    /// 1. every session whose target is already registered (known);
    /// 2. every remaining session: an update-only session updates the entry
    ///    with the same pid, or nothing; otherwise, in a complete round, the
    ///    entry with the same pid whose target is not in this round's live
    ///    set is rekeyed to the session's target and updated as known, and
    ///    in an incomplete round the entry with the same pid is updated as
    ///    known without rekeying; with no such entry, the session is added
    ///    as untracked;
    /// 3. only in a complete round, prune every entry whose target is not in
    ///    the live set (judged after all rekeys).
    pub fn handle_reconcile(&mut self, complete: bool, sessions: &[ReconcileSession]) {
        let now = self.clock.now();
        let mut broadcasts = Vec::new();
        let mut changed = false;
        let mut new_session_ids = Vec::new();
        let live: HashSet<&str> = sessions.iter().map(|s| s.target.as_str()).collect();

        let (registered, remaining): (Vec<&ReconcileSession>, Vec<&ReconcileSession>) = sessions
            .iter()
            .partition(|s| self.find(&s.target).is_some());

        for session in registered {
            let idx = self.find(&session.target);
            self.apply_reconcile_session_at(idx, session, now, false, &mut broadcasts, &mut new_session_ids);
            changed = true;
        }

        for session in remaining {
            // A duplicate target earlier in this step may have registered it.
            if let Some(i) = self.find(&session.target) {
                self.apply_reconcile_session_at(Some(i), session, now, false, &mut broadcasts, &mut new_session_ids);
                changed = true;
                continue;
            }
            if session.update_only {
                // Update-only: never create or rekey (§3.6).
                if let Some(i) = merge::find_by_pid(&self.agents, session.pid, |_| true) {
                    self.apply_reconcile_session_at(Some(i), session, now, false, &mut broadcasts, &mut new_session_ids);
                    changed = true;
                }
                continue;
            }
            let same_pid = if complete {
                merge::find_by_pid(&self.agents, session.pid, |e| !live.contains(e.target.as_str()))
            } else {
                merge::find_by_pid(&self.agents, session.pid, |_| true)
            };
            match same_pid {
                Some(i) if complete => {
                    let old_target =
                        std::mem::replace(&mut self.agents[i].target, session.target.clone());
                    log_info!(
                        self.logger,
                        "rekeyed target={} -> {} (reconcile, pid={:?})",
                        old_target,
                        session.target,
                        session.pid
                    );
                    // The rekey notice and the new target's status_changed
                    // are always sent, adjacent and in this order, so a
                    // subscriber never loses the session (§3.6 "rekey").
                    broadcasts.push(BroadcastEvent::AgentRemoved {
                        target: old_target,
                        pid: self.agents[i].pid,
                        reason: RemovalReason::Rekey,
                        to: Some(session.target.clone()),
                    });
                    self.apply_reconcile_session_at(Some(i), session, now, true, &mut broadcasts, &mut new_session_ids);
                }
                Some(i) => {
                    self.apply_reconcile_session_at(Some(i), session, now, false, &mut broadcasts, &mut new_session_ids);
                }
                None => {
                    self.apply_reconcile_session_at(None, session, now, false, &mut broadcasts, &mut new_session_ids);
                }
            }
            changed = true;
        }

        if complete {
            let mut i = 0;
            while i < self.agents.len() {
                if live.contains(self.agents[i].target.as_str()) {
                    i += 1;
                    continue;
                }
                let removed = self.agents.remove(i);
                log_info!(
                    self.logger,
                    "removed target={} (reconcile prune, was {:?})",
                    removed.target,
                    removed.status
                );
                broadcasts.push(BroadcastEvent::AgentRemoved {
                    target: removed.target,
                    pid: removed.pid,
                    reason: RemovalReason::Prune,
                    to: None,
                });
                changed = true;
            }
        }

        if changed {
            self.persist_state();
        }
        for event in broadcasts {
            let _ = self.events_tx.send(event);
        }
        self.unarchive_live_sessions(&new_session_ids);
    }

    /// Apply one reconcile round's gather result (§3.5, §4.2 "running
    /// reconcile") and record it as the reconcile status. A failed gather
    /// (`error`) has no live list, so nothing is applied. `reconcile_status`
    /// is broadcast, after the round's agent events, when `complete`,
    /// `permission_denied` or `error` differ from the previous round's (the
    /// first round always counts as a change); `finished_at` alone does not.
    pub fn apply_reconcile_round(&mut self, result: &GatherResult) -> ReconcileStatus {
        if result.error.is_none() {
            self.handle_reconcile(result.complete, &result.sessions);
        }
        let status = ReconcileStatus {
            complete: result.complete,
            permission_denied: result.permission_denied.clone(),
            error: result.error.clone(),
            finished_at: self.clock.now(),
        };
        let changed = self
            .reconcile_status
            .as_ref()
            .is_none_or(|previous| status.differs_in_outcome_from(previous));
        self.reconcile_status = Some(status.clone());
        if changed {
            let _ = self.events_tx.send(BroadcastEvent::ReconcileStatus(status.clone()));
        }
        status
    }

    /// The last completed round's result, for the `subscribe` snapshot.
    pub fn reconcile_status(&self) -> Option<ReconcileStatus> {
        self.reconcile_status.clone()
    }

    /// Apply one reconcile session (§3.5 step 3) to the entry at `idx`
    /// ("known"), or add it as a new entry when `idx` is `None`
    /// ("untracked"), overwriting the entry's pid when the session carries
    /// one (§3.6). `force_broadcast` sends `status_changed` even without an
    /// observable change (the one that follows a rekey, §3.6).
    fn apply_reconcile_session_at(
        &mut self,
        idx: Option<usize>,
        session: &ReconcileSession,
        now: i64,
        force_broadcast: bool,
        broadcasts: &mut Vec<BroadcastEvent>,
        new_session_ids: &mut Vec<String>,
    ) {
        let existing = idx.map(|i| &self.agents[i]);
        let Outcome::Updated { mut entry, previous } =
            transitions::apply_reconcile_session(existing, session, now)
        else {
            unreachable!("apply_reconcile_session never returns Ignored/Removed");
        };
        if session.pid.is_some() {
            entry.pid = session.pid;
        }

        match &previous {
            None => log_info!(
                self.logger,
                "registered target={} status={:?} (reconcile)",
                entry.target,
                entry.status
            ),
            Some(prev) if prev.status != entry.status => log_info!(
                self.logger,
                "transition target={} {:?} -> {:?} (reconcile)",
                entry.target,
                prev.status,
                entry.status
            ),
            Some(_) => {}
        }

        if previous.as_ref().is_none_or(|prev| prev.session_id != entry.session_id) {
            new_session_ids.push(entry.session_id.clone());
        }
        let should_broadcast = force_broadcast
            || match &previous {
                None => true,
                Some(prev) => entry.observably_differs_from(prev),
            };
        match idx {
            Some(i) => self.agents[i] = entry.clone(),
            None => self.agents.push(entry.clone()),
        }
        if should_broadcast {
            broadcasts.push(BroadcastEvent::StatusChanged {
                agent: entry.to_wire(),
                pid: entry.pid,
            });
        }
    }

    /// Stale sweep (§3.2, §9): drop entries whose `last_seen` is more than
    /// 24h old. Run at startup and every 60s by `server.rs`.
    pub fn sweep_stale(&mut self) {
        let now = self.clock.now();
        let mut removed_any = false;
        let mut i = 0;
        while i < self.agents.len() {
            if now - self.agents[i].last_seen > STALE_THRESHOLD_SECS {
                let removed = self.agents.remove(i);
                log_info!(
                    self.logger,
                    "removed target={} (stale, last_seen={} now={})",
                    removed.target,
                    removed.last_seen,
                    now
                );
                let _ = self.events_tx.send(BroadcastEvent::AgentRemoved {
                    target: removed.target,
                    pid: removed.pid,
                    reason: RemovalReason::Stale,
                    to: None,
                });
                removed_any = true;
            } else {
                i += 1;
            }
        }
        if removed_any {
            self.persist_state();
        }
    }

    pub fn handle_list(&self) -> ListResponse {
        ListResponse::new(self.agents.iter().map(AgentEntry::to_wire).collect())
    }

    pub fn handle_info(&self) -> InfoResponse {
        InfoResponse {
            ok: true,
            version: env!("CARGO_PKG_VERSION").to_string(),
            started_at: self.started_at,
            last_report_at: self.last_report_at,
        }
    }

    /// Snapshot for a freshly-connected subscriber (§4.2), leaving out the
    /// entry whose pid is the connection's `exclude_pid` (see
    /// `is_excluded`).
    pub fn snapshot(&self, exclude_pid: Option<u32>) -> Vec<Agent> {
        self.agents
            .iter()
            .filter(|entry| !is_excluded(exclude_pid, entry.pid))
            .map(AgentEntry::to_wire)
            .collect()
    }

    pub fn logger(&self) -> &Logger {
        &self.logger
    }

    // ---------- the starred and archived lists (§4.2, §4.6) ----------

    /// The current lists, for `marks` and the `subscribe` snapshot.
    pub fn marks(&self) -> Marks {
        self.marks.clone()
    }

    /// Persist the lists and broadcast `marks_changed`, after a change.
    fn marks_changed(&self, why: &str) {
        log_info!(
            self.logger,
            "conversation marks changed ({why}): starred={} archived={}",
            self.marks.starred.len(),
            self.marks.archived.len()
        );
        if let Err(e) = marks::save(&self.marks_path, &self.marks) {
            self.logger.error(format_args!("failed to persist {}: {e}", self.marks_path.display()));
        }
        let _ = self.events_tx.send(BroadcastEvent::MarksChanged(self.marks.clone()));
    }

    /// Whether the conversation is live (§4.2 "live judgement"): an entry
    /// has its session id, or the index reports it live.
    fn is_live(&self, session_id: &str, indexed: Option<&IndexedSession>) -> bool {
        indexed.is_some_and(|s| s.live) || self.agents.iter().any(|a| a.session_id == session_id)
    }

    /// Archive auto-release (§4.6) for sessions that just became an entry's
    /// session id: a live conversation is never archived.
    fn unarchive_live_sessions(&mut self, session_ids: &[String]) {
        let mut changed = false;
        for id in session_ids.iter().filter(|id| !id.is_empty()) {
            changed |= marks::remove(&mut self.marks.archived, id);
        }
        if changed {
            self.marks_changed("a live conversation left the archive");
        }
    }

    /// What every successful index catch-up applies to the marks (§4.2):
    /// drop the conversations not in the index, and take the live ones
    /// (over the whole index and the entries) out of the archive. Does not
    /// persist or broadcast; returns whether anything changed.
    fn settle_after_catch_up(&mut self, sessions: &[IndexedSession]) -> bool {
        let indexed: HashSet<&str> = sessions.iter().map(|s| s.session_id.as_str()).collect();
        let dropped = marks::drop_unindexed(&mut self.marks, &indexed);
        let before = self.marks.archived.len();
        let by_id: HashMap<&str, &IndexedSession> = sessions.iter().map(|s| (s.session_id.as_str(), s)).collect();
        let archived = std::mem::take(&mut self.marks.archived);
        self.marks.archived = archived
            .into_iter()
            .filter(|id| !self.is_live(id, by_id.get(id.as_str()).copied()))
            .collect();
        dropped || self.marks.archived.len() != before
    }

    /// After a successful catch-up that is not a mark request's
    /// (`conversations_search`, `conversations_index`, the warming — §4.2).
    pub fn apply_catch_up(&mut self, sessions: &[IndexedSession]) {
        if self.settle_after_catch_up(sessions) {
            self.marks_changed("catch-up");
        }
    }

    /// `star` (§4.2), after the catch-up that produced `sessions`.
    pub fn handle_star(
        &mut self,
        session_id: &str,
        position: Option<&StarPosition>,
        sessions: &[IndexedSession],
    ) -> Result<(), MarkError> {
        let dropped = self.settle_after_catch_up(sessions);
        let result = self.star_checked(session_id, position, sessions);
        let starred = matches!(result, Ok(true));
        if dropped || starred {
            self.marks_changed("star");
        }
        result.map(|_| ())
    }

    fn star_checked(
        &mut self,
        session_id: &str,
        position: Option<&StarPosition>,
        sessions: &[IndexedSession],
    ) -> Result<bool, MarkError> {
        let in_index = |id: &str| sessions.iter().any(|s| s.session_id == id);
        if !in_index(session_id) {
            return Err(MarkError::NotFound);
        }
        if self.marks.archived.iter().any(|id| id == session_id) {
            return Err(MarkError::Archived);
        }
        let position = position.cloned().unwrap_or(StarPosition::Edge(StarEdge::Bottom));
        if let StarPosition::Before { before } = &position
            && (!in_index(before) || !self.marks.starred.iter().any(|id| id == before))
        {
            return Err(MarkError::NotFound);
        }
        Ok(marks::star(&mut self.marks, session_id, &position))
    }

    /// `unstar` (§4.2): always ok.
    pub fn handle_unstar(&mut self, session_id: &str) {
        if marks::remove(&mut self.marks.starred, session_id) {
            self.marks_changed("unstar");
        }
    }

    /// `archive` (§4.2), after the catch-up that produced `sessions`.
    pub fn handle_archive(&mut self, session_id: &str, sessions: &[IndexedSession]) -> Result<(), MarkError> {
        let dropped = self.settle_after_catch_up(sessions);
        let result = match sessions.iter().find(|s| s.session_id == session_id) {
            None => Err(MarkError::NotFound),
            Some(indexed) if self.is_live(session_id, Some(indexed)) => Err(MarkError::Live),
            Some(_) => Ok(marks::archive(&mut self.marks, session_id)),
        };
        if dropped || matches!(result, Ok(true)) {
            self.marks_changed("archive");
        }
        result.map(|_| ())
    }

    /// `unarchive` (§4.2): always ok.
    pub fn handle_unarchive(&mut self, session_id: &str) {
        if marks::remove(&mut self.marks.archived, session_id) {
            self.marks_changed("unarchive");
        }
    }
}
