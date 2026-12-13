//! Message types and NDJSON codec shared by shiibar-ccd and shiibar-cc.
//!
//! Wire format: docs/DESIGN.md §4.2. Forward compatibility: deserialization
//! ignores unknown fields (serde default). Enums that a *client* observes
//! from the daemon (status, subscribe event kind) carry a `#[serde(other)]`
//! fallback so an unrecognized value doesn't fail the whole line.

pub mod codec;
pub mod label;
pub mod session;

use serde::{Deserialize, Serialize};

/// Agent status. `idle` / `working` / `waiting` per DESIGN.md §3.1 (3 values;
/// `blocked` was renamed to `waiting` and `done` was dropped in the state
/// model respec — `seen` no longer moves `done` to `idle`, it only clears
/// `unreviewed`, §3.2).
///
/// `Unknown` only exists for forward-compatible *deserialization* on the
/// client side (a future daemon version emitting a status this build
/// doesn't know about must not fail the line). shiibar-ccd itself never
/// constructs `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    Working,
    Waiting,
    #[serde(other)]
    Unknown,
}

/// A single agent entry as seen over the wire (list / snapshot / status_changed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub target: String,
    pub status: Status,
    /// Not yet focused since entering the current your-turn state (`waiting`,
    /// or `idle` right after completion). Only meaningful for `waiting` /
    /// `idle` (§3.2); `working` never carries it.
    pub unreviewed: bool,
    pub session_id: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub message: Option<String>,
    /// Last assistant reply as of the most recent completion (Stop with
    /// empty `background_tasks`), truncated to 200 chars (§9). Cleared when
    /// the entry transitions to `working` (§3.6). Forward-compatible
    /// addition (M5 T4, §4.2): `#[serde(default)]` so an older daemon build
    /// omitting this field on the wire still deserializes on a future
    /// client, and vice versa.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub last_assistant_message: Option<String>,
    /// Epoch seconds this entry was first registered (§3.6). Immutable
    /// after creation; the sort key for the dropdown's "Newest session"
    /// mode (§4.5). Forward-compatible addition (M5 T9, §4.2):
    /// `#[serde(default)]` so an older daemon build omitting this field on
    /// the wire still deserializes on a future client, and vice versa.
    #[serde(default)]
    pub created_at: i64,
    /// Epoch seconds of the last hook report received for this target
    /// (§3.6). NOT updated by reconcile or the stale sweep — only an actual
    /// hook report bumps it. The sort key for the dropdown's "Recent
    /// activity" mode (§4.5). Forward-compatible addition (M5 T9), same
    /// `#[serde(default)]` rationale as `created_at` above.
    #[serde(default)]
    pub last_report_at: i64,
    pub since: i64,
    pub last_seen: i64,
}

/// Hook event kind, the `event` of a `hook` request (§4.2): the seven events
/// wired up in `plugin/hooks/hooks.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PostToolUse,
    PostToolUseFailure,
    Notification,
    Stop,
    SessionEnd,
}

/// `SessionStart` source (§3.1). Only `compact` is behaviorally distinct
/// (it must not force the agent back to idle); every other source value
/// (including ones this build doesn't know about yet) is treated the same
/// as `startup`/`clear`/`resume`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStartSource {
    Startup,
    Clear,
    Resume,
    Compact,
    #[serde(other)]
    Other,
}

/// `Notification` sub-type (§3.4). Any value this build doesn't recognize
/// falls into `Unknown`, which is deliberately treated the same as the
/// waiting-inducing family (prefer a false alarm over a miss, DESIGN.md §3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationType {
    PermissionPrompt,
    AgentNeedsInput,
    ElicitationDialog,
    IdlePrompt,
    AuthSuccess,
    ElicitationComplete,
    ElicitationResponse,
    AgentCompleted,
    #[serde(other)]
    Unknown,
}

/// The values a hook can only collect inside its session (§4.1), as
/// `shiibar-cc-hook` reads them: the four environment variables the daemon
/// decides on. Each is present on the wire only when the variable is set to
/// a non-empty value (an unset and an empty variable lead to the same
/// decision — §4.1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEnv {
    #[serde(rename = "TERM_PROGRAM", skip_serializing_if = "Option::is_none", default)]
    pub term_program: Option<String>,
    /// Only consulted for Ghostty (§4.1).
    #[serde(rename = "TERM_PROGRAM_VERSION", skip_serializing_if = "Option::is_none", default)]
    pub term_program_version: Option<String>,
    /// Shape `wNtNpN:UUID` (§7-1).
    #[serde(rename = "ITERM_SESSION_ID", skip_serializing_if = "Option::is_none", default)]
    pub iterm_session_id: Option<String>,
    /// `sdk-cli` marks a non-interactive session (§8.67).
    #[serde(rename = "CLAUDE_CODE_ENTRYPOINT", skip_serializing_if = "Option::is_none", default)]
    pub claude_code_entrypoint: Option<String>,
}

impl HookEnv {
    /// The names of the variables a `HookEnv` carries, in wire order.
    pub const VARIABLES: [&'static str; 4] = [
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "ITERM_SESSION_ID",
        "CLAUDE_CODE_ENTRYPOINT",
    ];

    /// Build from a variable lookup, keeping only set, non-empty values.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let read = |name: &str| lookup(name).filter(|v| !v.is_empty());
        Self {
            term_program: read("TERM_PROGRAM"),
            term_program_version: read("TERM_PROGRAM_VERSION"),
            iterm_session_id: read("ITERM_SESSION_ID"),
            claude_code_entrypoint: read("CLAUDE_CODE_ENTRYPOINT"),
        }
    }
}

/// A hook's report (`{"cmd":"hook",...}`, §4.2), sent by `shiibar-cc-hook`.
/// It carries only what the hook can collect inside its session; the daemon
/// decides everything else (whether to do anything, the target, the
/// extracted and truncated fields — §4.1). No response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookRequest {
    /// The hook event name (the hook's argument).
    pub event: HookEvent,
    /// The hook JSON from stdin, minus `tool_input` and `tool_response`
    /// (§4.1: the daemon does not use them, and they can be large).
    pub payload: serde_json::Value,
    #[serde(default)]
    pub env: HookEnv,
    /// The ancestor walk's result (§4.1): the pid and tty of the first
    /// ancestor with a controlling terminal. Both are omitted when the walk
    /// found none, or did not run (a non-interactive session).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tty: Option<String>,
    /// When the hook ran (epoch seconds, the hook's clock). Display-only
    /// (§3.6).
    pub ts: i64,
}

impl HookRequest {
    /// Top-level hook JSON fields the hook removes before sending (§4.1):
    /// PostToolUse and similar events carry a tool's whole input and output
    /// in them, the daemon does not use them, and a large payload could miss
    /// the hook's 1-second send limit — losing a PostToolUse that would
    /// release `waiting`.
    pub const OMITTED_PAYLOAD_FIELDS: [&'static str; 2] = ["tool_input", "tool_response"];

    /// Remove `OMITTED_PAYLOAD_FIELDS` from a hook JSON object (anything
    /// else is left as it is).
    pub fn omit_unused_payload_fields(payload: &mut serde_json::Value) {
        if let Some(object) = payload.as_object_mut() {
            for field in Self::OMITTED_PAYLOAD_FIELDS {
                object.remove(field);
            }
        }
    }
}

/// One live session of a reconcile round (§3.5/§4.2 "running reconcile"):
/// produced by the gather in `shiibar-cc-client` and applied by the daemon
/// in the same process. Not a wire type: the `reconcile` request carries no
/// sessions. `status` is already translated to shiibar's 3-value
/// vocabulary (busy/shell -> working, waiting -> waiting, idle -> idle,
/// §3.5) — the application never sees the `claude agents` vocabulary.
#[derive(Debug, Clone, PartialEq)]
pub struct ReconcileSession {
    pub target: String,
    pub session_id: String,
    pub cwd: String,
    pub status: Status,
    /// `waitingFor` from `claude agents`, only meaningful when `status` is
    /// `waiting` (§3.5/§3.6).
    pub waiting_for: Option<String>,
    /// pid from the `claude agents` list (§3.5). A session without it is
    /// matched by target only (§3.6 "merging by pid").
    pub pid: Option<u32>,
    /// Update-only session (§3.5): a session that matched no terminal scan
    /// in a round where some scan was failed or incomplete. The daemon only
    /// updates an already-registered entry (same target, or else same pid)
    /// with it, and never creates an entry or rekeys one from it.
    pub update_only: bool,
}

/// The reconcile status (§4.2 "running reconcile"): the result of the last
/// completed round, held by the daemon (never persisted) and sent in the
/// `reconcile` response, the `subscribe` snapshot and the
/// `reconcile_status` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileStatus {
    /// Whether every terminal scan the round attempted was complete; false
    /// for a round whose gather failed.
    pub complete: bool,
    /// Target prefixes (`iterm2` / `apple-terminal` / `ghostty`) of the
    /// terminals whose scan hit an Automation (TCC) denial, in the order of
    /// the dispatch rule (§4.3). Empty without a denial.
    #[serde(default)]
    pub permission_denied: Vec<String>,
    /// Why the gather failed (`claude agents` could not run, or its output
    /// could not be read — §3.5); `null` for every other round. Always on
    /// the wire, as `null` when absent.
    #[serde(default)]
    pub error: Option<String>,
    /// When the round finished (epoch seconds, daemon clock).
    pub finished_at: i64,
}

impl ReconcileStatus {
    /// Whether two statuses differ in what `reconcile_status` reports: a
    /// change in `finished_at` alone is not one (§4.2).
    pub fn differs_in_outcome_from(&self, other: &ReconcileStatus) -> bool {
        self.complete != other.complete
            || self.permission_denied != other.permission_denied
            || self.error != other.error
    }
}

/// Requests a client may send, tagged by `cmd` (§4.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Hook(HookRequest),
    List,
    /// Stream the agent events (§4.2). With `exclude_pid`, the entry whose
    /// pid equals it is left out of this connection's snapshot `agents`,
    /// `status_changed` and `agent_removed`; an entry with an unknown pid
    /// is not. `shiibar-cc subscribe` sends its own `claude` process's pid
    /// (§4.4); the app sends none.
    Subscribe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exclude_pid: Option<u32>,
    },
    Remove { target: String },
    Seen { target: String },
    Info,
    Shutdown,
    /// Run one reconcile round (§3.5/§4.2): the daemon gathers and applies,
    /// then answers with a `ReconcileResponse` for the first round that
    /// started after this request arrived.
    Reconcile,
    /// Jump to the target's terminal tab (§4.2). On success the daemon
    /// applies `seen` for the target before answering (`FocusResponse`).
    Focus { target: String },
    /// The frontmost supported terminal's session target (`FocusedResponse`).
    Focused,
    /// Open a new terminal window running `claude --resume <session_id>` in
    /// `cwd` (`--fork-session` appended when `fork`) — the app's Resume and
    /// Branch (§4.2, §4.6). Answered with `ResumeResponse`.
    OpenResumeWindow {
        cwd: String,
        session_id: String,
        terminal: TerminalKind,
        #[serde(default)]
        fork: bool,
    },
    /// Run the setup checks (§4.4 doctor) inside the daemon (`DoctorResponse`).
    Doctor,
    /// Catch up the conversations index, then search it (§4.6). An empty or
    /// blank `query` lists every conversation (`ConversationsSearchResponse`).
    ConversationsSearch {
        #[serde(default)]
        query: String,
    },
    /// One conversation's utterances from the index (§4.6), without a
    /// catch-up (`ConversationsShowResponse`).
    ConversationsShow { session_id: String },
    /// Catch up the conversations index. Answered with a stream of
    /// `IndexEvent` lines that ends with `done` or `error` (§4.2).
    ConversationsIndex,
    /// The starred and archived lists (§4.2, §4.6), answered with
    /// `MarksResponse`.
    Marks,
    /// Star a conversation, or move a starred one (§4.2). A missing
    /// `position` is `bottom`. Answered with `AckResponse`, or an
    /// `ErrorResponse` whose `error` is one of the `MARK_*` reasons.
    Star {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<StarPosition>,
    },
    /// Remove a star (§4.2). Always ok.
    Unstar { session_id: String },
    /// Archive a conversation, removing its star (§4.2).
    Archive { session_id: String },
    /// Remove a conversation from the archived list (§4.2). Always ok.
    Unarchive { session_id: String },
}

/// Where `star` places the conversation in the starred list (§4.2):
/// `"top"`, `"bottom"` or `{"before":"<session_id>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StarPosition {
    Edge(StarEdge),
    Before { before: String },
}

/// The two ends of the starred list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarEdge {
    Top,
    Bottom,
}

/// `error` of a mark request for a session id not in the conversations
/// index (or a `before` session id that is not starred) (§4.2).
pub const MARK_NOT_FOUND: &str = "not_found";
/// `error` of `star` for an archived conversation (§4.2).
pub const MARK_ARCHIVED: &str = "archived";
/// `error` of `archive` for a live conversation (§4.2).
pub const MARK_LIVE: &str = "live";

/// The starred list (in the user's order) and the archived list (newest
/// archive first) (§4.2, §4.6).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks {
    #[serde(default)]
    pub starred: Vec<String>,
    #[serde(default)]
    pub archived: Vec<String>,
}

/// Response to `marks` (§4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarksResponse {
    pub ok: bool,
    #[serde(flatten)]
    pub marks: Marks,
}

/// The terminal `open_resume_window` opens in (§4.2): the target prefixes
/// without the trailing `:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalKind {
    #[serde(rename = "iterm2")]
    Iterm2,
    #[serde(rename = "apple-terminal")]
    AppleTerminal,
    #[serde(rename = "ghostty")]
    Ghostty,
}

impl TerminalKind {
    /// Parse the wire value (`iterm2` / `apple-terminal` / `ghostty`).
    /// Anything else is rejected by the caller.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "iterm2" => Some(TerminalKind::Iterm2),
            "apple-terminal" => Some(TerminalKind::AppleTerminal),
            "ghostty" => Some(TerminalKind::Ghostty),
            _ => None,
        }
    }
}

/// The outcome of a `focus` request (§4.2). `Unknown` is the forward-compat
/// fallback for a client; the daemon never sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusOutcome {
    /// The tab was brought to the front, and `seen` was applied.
    Focused,
    /// No terminal session matches the target (the tab may be closed, the
    /// terminal is not running, or the target's prefix is unknown or empty).
    NotFound,
    /// A `process:` target: a terminal Shiibar CC can't drive, so there is no
    /// tab to jump to. No osascript runs.
    NotJumpable,
    /// The Automation (TCC) permission for the terminal is denied.
    PermissionDenied,
    #[serde(other)]
    Unknown,
}

/// Response to `focus` (§4.2). `message` is the user-facing text for
/// `not_jumpable` and `permission_denied`, `null` otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusResponse {
    pub ok: bool,
    pub focus: FocusOutcome,
    #[serde(default)]
    pub message: Option<String>,
}

/// Response to `focused` (§4.2). An Automation (TCC) denial is an `ok`
/// result with `permission_denied` true and no target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusedResponse {
    pub ok: bool,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub permission_denied: bool,
}

/// The outcome of an `open_resume_window` request (§4.2). `Unknown` is the
/// forward-compat fallback for a client; the daemon never sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeOutcome {
    Opened,
    PermissionDenied,
    #[serde(other)]
    Unknown,
}

/// Response to `open_resume_window` (§4.2). `message` is the user-facing
/// text for `permission_denied`, `null` otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeResponse {
    pub ok: bool,
    pub resume: ResumeOutcome,
    #[serde(default)]
    pub message: Option<String>,
}

/// One doctor check's result (§4.4). `info` is a check that was skipped
/// because there is nothing to check (a terminal that is not running), not a
/// problem. `Unknown` is the forward-compat fallback for a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Info,
    Warn,
    Fail,
    #[serde(other)]
    Unknown,
}

/// One doctor check (§4.4). `hint` is a short pointer to the remedy, `null`
/// when there is nothing actionable to add.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub id: String,
    pub status: CheckStatus,
    pub summary: String,
    #[serde(default)]
    pub hint: Option<String>,
}

impl DoctorCheck {
    /// The human-facing line of `shiibar-cc doctor`: `[tag] summary (hint)`,
    /// or `[tag] summary` without a hint. An unknown status shows as `[warn]`
    /// (surfaced, neither hidden as ok nor overstated as a failure).
    pub fn human_line(&self) -> String {
        let tag = match self.status {
            CheckStatus::Ok => "[ok]  ",
            CheckStatus::Info => "[info]",
            CheckStatus::Warn | CheckStatus::Unknown => "[warn]",
            CheckStatus::Fail => "[fail]",
        };
        match &self.hint {
            Some(h) => format!("{tag} {} ({h})", self.summary),
            None => format!("{tag} {}", self.summary),
        }
    }
}

/// Response to `doctor` (§4.2, §4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorResponse {
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
}

/// One conversation in a search result (§4.4, §4.6). `last_prompt` is the
/// head of the last human utterance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub updated_at: i64,
    pub live: bool,
    pub last_prompt: Option<String>,
    /// One plain-text line of the messages around the latest occurrence of
    /// a query term (§4.6 "search"). Only a search with a non-blank query
    /// whose terms occur in the messages has it; the key is omitted
    /// otherwise, and a response without it (an older daemon) reads as
    /// None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// Response to `conversations_search` (§4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationsSearchResponse {
    pub ok: bool,
    pub conversations: Vec<ConversationSummary>,
}

/// One utterance of a conversation (§4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationMessage {
    pub seq: i64,
    pub role: String,
    pub text: String,
}

/// A conversation's utterances (§4.4). `updated_at` equals the search
/// result's `updated_at` for the same conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationDetail {
    pub session_id: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub updated_at: i64,
    pub messages: Vec<ConversationMessage>,
}

/// Response to `conversations_show` (§4.2): `conversation` is `null` when
/// the session id is not in the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationsShowResponse {
    pub ok: bool,
    pub conversation: Option<ConversationDetail>,
}

/// One line of the `conversations_index` stream (§4.2, §4.4). `start` can
/// appear more than once and the counters are not monotonic (the waiting
/// request relays the running build's progress); the stream ends with
/// `done` or `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum IndexEvent {
    /// `full_build`: a full build (first build, schema version rebuild,
    /// corruption recovery) rather than an incremental catch-up.
    Start { total: u64, full_build: bool },
    Progress { done: u64, total: u64 },
    Done { indexed: u64, removed: u64 },
    Error { message: String },
}

/// Generic `{"ok":false,"error":"..."}` response, used for malformed JSON
/// and unknown `cmd` (§4.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub ok: bool,
    pub error: String,
}

impl ErrorResponse {
    pub fn new(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: error.into(),
        }
    }
}

/// `{"ok":true}` — response to `remove` / `seen` / `shutdown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckResponse {
    pub ok: bool,
}

impl Default for AckResponse {
    fn default() -> Self {
        Self { ok: true }
    }
}

/// Response to `{"cmd":"list"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListResponse {
    pub ok: bool,
    pub agents: Vec<Agent>,
}

impl ListResponse {
    pub fn new(agents: Vec<Agent>) -> Self {
        Self { ok: true, agents }
    }
}

/// Response to `{"cmd":"info"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InfoResponse {
    pub ok: bool,
    pub version: String,
    pub started_at: i64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub last_report_at: Option<i64>,
}

/// Response to `{"cmd":"reconcile"}` (§4.2). `ok` stays true for a round
/// whose gather failed: the request was handled, and `reconcile.error`
/// carries the failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileResponse {
    pub ok: bool,
    pub reconcile: ReconcileStatus,
}

impl ReconcileResponse {
    pub fn new(reconcile: ReconcileStatus) -> Self {
        Self { ok: true, reconcile }
    }
}

/// Why an entry was deleted (§3.6, §4.2): which of the four deletion paths
/// produced this `agent_removed`. The menu bar app uses this to decide
/// whether to sweep delivered notifications for the target (§4.5) — it
/// must NOT do so for `SessionEnd` (closing the pane shouldn't wipe an
/// unread completion toast), but may for the others.
///
/// `Unknown` is both the `#[serde(other)]` fallback for a reason string a
/// future daemon version might add, and the `Default` used by
/// `#[serde(default)]` when reading a pre-M4 `agent_removed` line that has
/// no `reason` field at all. Per DESIGN.md §4.2, an unrecognized reason is
/// treated the same as `Remove` by consumers, so `Unknown` behaves like
/// `Remove` everywhere except in this enum's own wire representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalReason {
    /// SessionEnd hook (pane closed).
    SessionEnd,
    /// `last_seen` older than the stale threshold (§9).
    Stale,
    /// Manual `shiibar-cc remove` / `{"cmd":"remove"}`.
    Remove,
    /// reconcile prune: target absent from a complete `claude agents` scan.
    Prune,
    /// Not a deletion: a complete reconcile moved the entry to a new target
    /// (§3.6 "merging by pid"). The `agent_removed` event carries the new
    /// target in `to`, and the new target's `status_changed` follows
    /// immediately (§4.2).
    Rekey,
    #[serde(other)]
    #[default]
    Unknown,
}

/// Events pushed on a `subscribe` connection (§4.2). `Unknown` is the
/// forward-compat fallback for a future daemon version's client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SubscribeEvent {
    /// `reconcile` is the reconcile status, `null` until a round has
    /// completed (§4.2). Missing on the wire reads as `null`.
    Snapshot {
        agents: Vec<Agent>,
        #[serde(default)]
        reconcile: Option<ReconcileStatus>,
        /// The starred and archived lists (§4.2). Missing on the wire
        /// reads as both lists empty.
        #[serde(default)]
        marks: Marks,
    },
    StatusChanged { agent: Agent },
    AgentRemoved {
        target: String,
        #[serde(default)]
        reason: RemovalReason,
        /// The new target; present only when `reason` is `rekey` (§4.2).
        #[serde(skip_serializing_if = "Option::is_none", default)]
        to: Option<String>,
    },
    /// A round completed and its `complete` / `permission_denied` /
    /// `error` differ from the previous completed round's (§4.2).
    ReconcileStatus { reconcile: ReconcileStatus },
    /// The starred or archived list changed; both lists in full (§4.2).
    MarksChanged {
        #[serde(default)]
        starred: Vec<String>,
        #[serde(default)]
        archived: Vec<String>,
    },
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_request_round_trips_and_matches_wire_example() {
        // §4.2 wire example: env carries only the set variables, and the
        // payload is the hook JSON as the hook read it.
        let line = r#"{"cmd":"hook","event":"Stop","payload":{"cwd":"/path","hook_event_name":"Stop","session_id":"s1"},"env":{"TERM_PROGRAM":"iTerm.app","ITERM_SESSION_ID":"w0t0p0:D2DA6A1F"},"pid":48213,"tty":"/dev/ttys006","ts":1751600000}"#;
        let req: Request = serde_json::from_str(line).unwrap();
        let expected = Request::Hook(HookRequest {
            event: HookEvent::Stop,
            payload: serde_json::json!({"session_id": "s1", "cwd": "/path", "hook_event_name": "Stop"}),
            env: HookEnv {
                term_program: Some("iTerm.app".into()),
                term_program_version: None,
                iterm_session_id: Some("w0t0p0:D2DA6A1F".into()),
                claude_code_entrypoint: None,
            },
            pid: Some(48213),
            tty: Some("/dev/ttys006".into()),
            ts: 1751600000,
        });
        assert_eq!(req, expected);
        assert_eq!(serde_json::to_string(&expected).unwrap(), line);
    }

    #[test]
    fn hook_request_without_a_walk_result_omits_pid_and_tty() {
        let req = Request::Hook(HookRequest {
            event: HookEvent::SessionEnd,
            payload: serde_json::json!({"session_id": "s1"}),
            env: HookEnv::default(),
            pid: None,
            tty: None,
            ts: 7,
        });
        let s = serde_json::to_string(&req).unwrap();
        assert_eq!(s, r#"{"cmd":"hook","event":"SessionEnd","payload":{"session_id":"s1"},"env":{},"ts":7}"#);
        assert_eq!(serde_json::from_str::<Request>(&s).unwrap(), req);
    }

    #[test]
    fn hook_request_without_env_reads_as_empty_env() {
        let line = r#"{"cmd":"hook","event":"Stop","payload":{},"ts":1}"#;
        let Request::Hook(h) = serde_json::from_str(line).unwrap() else { panic!("expected hook") };
        assert_eq!(h.env, HookEnv::default());
        assert_eq!((h.pid, h.tty), (None, None));
    }

    #[test]
    fn hook_env_from_lookup_keeps_only_set_non_empty_values() {
        let env = HookEnv::from_lookup(|name| match name {
            "TERM_PROGRAM" => Some("ghostty".into()),
            "TERM_PROGRAM_VERSION" => Some("1.4.0".into()),
            "ITERM_SESSION_ID" => Some(String::new()),
            _ => None,
        });
        assert_eq!(
            env,
            HookEnv {
                term_program: Some("ghostty".into()),
                term_program_version: Some("1.4.0".into()),
                iterm_session_id: None,
                claude_code_entrypoint: None,
            }
        );
        assert_eq!(
            serde_json::to_string(&env).unwrap(),
            r#"{"TERM_PROGRAM":"ghostty","TERM_PROGRAM_VERSION":"1.4.0"}"#
        );
    }

    #[test]
    fn omit_unused_payload_fields_removes_only_tool_input_and_tool_response() {
        let mut payload = serde_json::json!({
            "session_id": "s1",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
            "tool_response": {"stdout": "a\nb"}
        });
        HookRequest::omit_unused_payload_fields(&mut payload);
        assert_eq!(payload, serde_json::json!({"session_id": "s1", "tool_name": "Bash"}));

        let mut not_an_object = serde_json::json!([1, 2]);
        HookRequest::omit_unused_payload_fields(&mut not_an_object);
        assert_eq!(not_an_object, serde_json::json!([1, 2]));
    }

    #[test]
    fn report_is_no_longer_a_request() {
        // §4.2: `report` was replaced by `hook`; the daemon answers it like
        // any unknown command.
        let line = r#"{"cmd":"report","event":"Stop","target":"t","session_id":"s","cwd":"/c","ts":1}"#;
        assert!(serde_json::from_str::<Request>(line).is_err());
    }

    #[test]
    fn unknown_notification_type_falls_back_to_unknown() {
        let t: NotificationType = serde_json::from_str(r#""some_future_type""#).unwrap();
        assert_eq!(t, NotificationType::Unknown);
    }

    #[test]
    fn unknown_status_falls_back_to_unknown_for_forward_compat() {
        let v: Status = serde_json::from_str(r#""future_status""#).unwrap();
        assert_eq!(v, Status::Unknown);
    }

    #[test]
    fn pre_respec_status_strings_fall_back_to_unknown() {
        // M1M2 respec migration policy: a state.json written by the old
        // 4-value-status model has `blocked` / `done` strings that no
        // longer exist. No migration code is written for this — they
        // deserialize to `Unknown` and get corrected/pruned by the next
        // reconcile (M1M2-respec brief).
        for legacy in ["blocked", "done"] {
            let v: Status = serde_json::from_str(&format!("{legacy:?}")).unwrap();
            assert_eq!(v, Status::Unknown, "legacy status {legacy:?} must fall back to Unknown");
        }
    }

    #[test]
    fn unknown_subscribe_event_falls_back_to_unknown() {
        let v: SubscribeEvent = serde_json::from_str(r#"{"event":"future_event","foo":"bar"}"#).unwrap();
        assert_eq!(v, SubscribeEvent::Unknown);
    }

    #[test]
    fn agent_removed_matches_wire_example_with_reason() {
        let line = r#"{"event":"agent_removed","target":"…","reason":"session_end"}"#;
        let v: SubscribeEvent = serde_json::from_str(line).unwrap();
        assert_eq!(
            v,
            SubscribeEvent::AgentRemoved {
                target: "…".to_string(),
                reason: RemovalReason::SessionEnd,
                to: None,
            }
        );
    }

    #[test]
    fn agent_removed_reason_defaults_to_unknown_when_field_absent() {
        // Forward/backward compat (§4.2): a pre-M4 agent_removed line has no
        // `reason` field at all. `#[serde(default)]` must still parse it.
        let line = r#"{"event":"agent_removed","target":"t"}"#;
        let v: SubscribeEvent = serde_json::from_str(line).unwrap();
        assert_eq!(
            v,
            SubscribeEvent::AgentRemoved {
                target: "t".to_string(),
                reason: RemovalReason::Unknown,
                to: None,
            }
        );
    }

    #[test]
    fn agent_removed_unrecognized_reason_falls_back_to_unknown() {
        let line = r#"{"event":"agent_removed","target":"t","reason":"some_future_reason"}"#;
        let v: SubscribeEvent = serde_json::from_str(line).unwrap();
        match v {
            SubscribeEvent::AgentRemoved { reason, .. } => assert_eq!(reason, RemovalReason::Unknown),
            other => panic!("expected AgentRemoved, got {other:?}"),
        }
    }

    #[test]
    fn all_four_removal_reasons_round_trip() {
        for (reason, wire) in [
            (RemovalReason::SessionEnd, "session_end"),
            (RemovalReason::Stale, "stale"),
            (RemovalReason::Remove, "remove"),
            (RemovalReason::Prune, "prune"),
        ] {
            let event = SubscribeEvent::AgentRemoved {
                target: "t".to_string(),
                reason,
                to: None,
            };
            let s = serde_json::to_string(&event).unwrap();
            assert!(s.contains(&format!(r#""reason":"{wire}""#)), "got {s}");
            let back: SubscribeEvent = serde_json::from_str(&s).unwrap();
            assert_eq!(back, event);
        }
    }

    #[test]
    fn unknown_cmd_fails_to_deserialize_as_request() {
        // The daemon is responsible for turning this Err into
        // {"ok":false,"error":"..."} — Request itself has no catch-all,
        // since "unknown cmd" is a server-side error case, not a
        // forward-compat client concern (§4.2).
        let err = serde_json::from_str::<Request>(r#"{"cmd":"frobnicate"}"#);
        assert!(err.is_err());
    }

    #[test]
    fn error_response_shape() {
        let r = ErrorResponse::new("bad json");
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(s, r#"{"ok":false,"error":"bad json"}"#);
    }

    #[test]
    fn list_response_omits_task_and_message_when_absent() {
        let agent = Agent {
            target: "t".into(),
            status: Status::Idle,
            unreviewed: false,
            session_id: "s".into(),
            cwd: "/c".into(),
            task: None,
            message: None,
            last_assistant_message: None,
            created_at: 0,
            last_report_at: 0,
            since: 1,
            last_seen: 2,
        };
        let s = serde_json::to_string(&agent).unwrap();
        assert!(!s.contains("task"));
        assert!(!s.contains("message"));
        assert!(!s.contains("last_assistant_message"));
    }

    #[test]
    fn agent_wire_carries_last_assistant_message_when_present() {
        // §4.2: `last_assistant_message` is a forward-compatible addition to
        // the wire `Agent` (M5 T4).
        let agent = Agent {
            target: "t".into(),
            status: Status::Idle,
            unreviewed: true,
            session_id: "s".into(),
            cwd: "/c".into(),
            task: Some("implement the docs build".into()),
            message: None,
            last_assistant_message: Some("Done. All 54 tests pass.".into()),
            created_at: 100,
            last_report_at: 200,
            since: 1,
            last_seen: 2,
        };
        let s = serde_json::to_string(&agent).unwrap();
        assert!(s.contains(r#""last_assistant_message":"Done. All 54 tests pass.""#));
        let back: Agent = serde_json::from_str(&s).unwrap();
        assert_eq!(back, agent);
    }

    #[test]
    fn agent_wire_without_last_assistant_message_field_still_deserializes() {
        // Backward compat: a pre-M5 daemon's `Agent` line has no
        // `last_assistant_message` key at all.
        let line = r#"{"target":"t","status":"idle","unreviewed":false,"session_id":"s","cwd":"/c","since":1,"last_seen":2}"#;
        let agent: Agent = serde_json::from_str(line).unwrap();
        assert_eq!(agent.last_assistant_message, None);
    }

    #[test]
    fn agent_wire_carries_created_at_and_last_report_at_when_present() {
        // §4.2/§3.6: `created_at` / `last_report_at` are the sort keys for
        // the dropdown's "Newest session" / "Recent activity" modes (M5 T9).
        let agent = Agent {
            target: "t".into(),
            status: Status::Idle,
            unreviewed: false,
            session_id: "s".into(),
            cwd: "/c".into(),
            task: None,
            message: None,
            last_assistant_message: None,
            created_at: 100,
            last_report_at: 200,
            since: 1,
            last_seen: 2,
        };
        let s = serde_json::to_string(&agent).unwrap();
        assert!(s.contains(r#""created_at":100"#));
        assert!(s.contains(r#""last_report_at":200"#));
        let back: Agent = serde_json::from_str(&s).unwrap();
        assert_eq!(back, agent);
    }

    #[test]
    fn agent_wire_without_created_at_or_last_report_at_field_still_deserializes() {
        // Forward/backward compat (M5 T9, §4.2): a pre-M5 daemon's `Agent`
        // line has neither key at all; both must default to 0 rather than
        // failing the line.
        let line = r#"{"target":"t","status":"idle","unreviewed":false,"session_id":"s","cwd":"/c","since":1,"last_seen":2}"#;
        let agent: Agent = serde_json::from_str(line).unwrap();
        assert_eq!(agent.created_at, 0);
        assert_eq!(agent.last_report_at, 0);
    }

    #[test]
    fn reconcile_request_is_the_bare_command() {
        // §4.2: the request carries no sessions; the daemon gathers itself.
        let req: Request = serde_json::from_str(r#"{"cmd":"reconcile"}"#).unwrap();
        assert_eq!(req, Request::Reconcile);
        assert_eq!(serde_json::to_string(&Request::Reconcile).unwrap(), r#"{"cmd":"reconcile"}"#);
    }

    #[test]
    fn subscribe_request_carries_exclude_pid_only_when_given() {
        // §4.2: `exclude_pid` may be left out (the app sends none).
        let bare: Request = serde_json::from_str(r#"{"cmd":"subscribe"}"#).unwrap();
        assert_eq!(bare, Request::Subscribe { exclude_pid: None });
        assert_eq!(
            serde_json::to_string(&Request::Subscribe { exclude_pid: None }).unwrap(),
            r#"{"cmd":"subscribe"}"#
        );
        let line = r#"{"cmd":"subscribe","exclude_pid":48213}"#;
        let req: Request = serde_json::from_str(line).unwrap();
        assert_eq!(req, Request::Subscribe { exclude_pid: Some(48213) });
        assert_eq!(serde_json::to_string(&req).unwrap(), line);
    }

    #[test]
    fn reconcile_response_matches_wire_example() {
        // §4.2: `error` is always present, as null when the gather succeeded.
        let resp = ReconcileResponse::new(ReconcileStatus {
            complete: true,
            permission_denied: vec![],
            error: None,
            finished_at: 1751600300,
        });
        assert_eq!(
            serde_json::to_string(&resp).unwrap(),
            r#"{"ok":true,"reconcile":{"complete":true,"permission_denied":[],"error":null,"finished_at":1751600300}}"#
        );
        let line = r#"{"ok":true,"reconcile":{"complete":false,"permission_denied":["iterm2","ghostty"],"error":null,"finished_at":7}}"#;
        let back: ReconcileResponse = serde_json::from_str(line).unwrap();
        assert_eq!(back.reconcile.permission_denied, vec!["iterm2", "ghostty"]);
        assert!(!back.reconcile.complete);
    }

    #[test]
    fn snapshot_carries_the_reconcile_status_as_null_until_a_round_completed() {
        let snapshot = SubscribeEvent::Snapshot { agents: vec![], reconcile: None, marks: Marks::default() };
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"event":"snapshot","agents":[],"reconcile":null,"marks":{"starred":[],"archived":[]}}"#
        );
        // Missing on the wire reads as null too.
        let old: SubscribeEvent = serde_json::from_str(r#"{"event":"snapshot","agents":[]}"#).unwrap();
        assert_eq!(old, snapshot);
    }

    #[test]
    fn mark_requests_match_the_wire_examples() {
        let cases: [(&str, Request); 7] = [
            (r#"{"cmd":"marks"}"#, Request::Marks),
            (
                r#"{"cmd":"star","session_id":"s1","position":"top"}"#,
                Request::Star { session_id: "s1".into(), position: Some(StarPosition::Edge(StarEdge::Top)) },
            ),
            (
                r#"{"cmd":"star","session_id":"s1","position":{"before":"s2"}}"#,
                Request::Star { session_id: "s1".into(), position: Some(StarPosition::Before { before: "s2".into() }) },
            ),
            (r#"{"cmd":"star","session_id":"s1"}"#, Request::Star { session_id: "s1".into(), position: None }),
            (r#"{"cmd":"unstar","session_id":"s1"}"#, Request::Unstar { session_id: "s1".into() }),
            (r#"{"cmd":"archive","session_id":"s1"}"#, Request::Archive { session_id: "s1".into() }),
            (r#"{"cmd":"unarchive","session_id":"s1"}"#, Request::Unarchive { session_id: "s1".into() }),
        ];
        for (line, expected) in cases {
            assert_eq!(serde_json::from_str::<Request>(line).unwrap(), expected, "{line}");
            assert_eq!(serde_json::to_string(&expected).unwrap(), line);
        }
    }

    #[test]
    fn marks_responses_and_events_match_the_wire_examples() {
        let resp = MarksResponse { ok: true, marks: Marks { starred: vec!["a".into()], archived: vec!["b".into()] } };
        let line = r#"{"ok":true,"starred":["a"],"archived":["b"]}"#;
        assert_eq!(serde_json::to_string(&resp).unwrap(), line);
        assert_eq!(serde_json::from_str::<MarksResponse>(line).unwrap(), resp);
        let event = SubscribeEvent::MarksChanged { starred: vec!["a".into()], archived: vec![] };
        let line = r#"{"event":"marks_changed","starred":["a"],"archived":[]}"#;
        assert_eq!(serde_json::to_string(&event).unwrap(), line);
        assert_eq!(serde_json::from_str::<SubscribeEvent>(line).unwrap(), event);
    }

    #[test]
    fn reconcile_status_event_round_trips() {
        let line = r#"{"event":"reconcile_status","reconcile":{"complete":false,"permission_denied":[],"error":"claude agents could not be run: not found","finished_at":9}}"#;
        let event: SubscribeEvent = serde_json::from_str(line).unwrap();
        let SubscribeEvent::ReconcileStatus { reconcile } = &event else {
            panic!("expected reconcile_status, got {event:?}")
        };
        assert_eq!(reconcile.error.as_deref(), Some("claude agents could not be run: not found"));
        assert_eq!(serde_json::to_string(&event).unwrap(), line);
    }

    #[test]
    fn reconcile_status_outcome_ignores_finished_at() {
        let a = ReconcileStatus { complete: true, permission_denied: vec![], error: None, finished_at: 1 };
        let later = ReconcileStatus { finished_at: 2, ..a.clone() };
        assert!(!later.differs_in_outcome_from(&a));
        assert!(ReconcileStatus { complete: false, ..a.clone() }.differs_in_outcome_from(&a));
        assert!(ReconcileStatus { permission_denied: vec!["iterm2".into()], ..a.clone() }.differs_in_outcome_from(&a));
        assert!(ReconcileStatus { error: Some("e".into()), ..a.clone() }.differs_in_outcome_from(&a));
    }

    #[test]
    fn agent_removed_rekey_round_trips_with_to() {
        // §4.2: a `rekey` agent_removed carries the new target in `to`.
        let line = r#"{"event":"agent_removed","target":"process:48213","reason":"rekey","to":"iterm2:D2DA6A1F"}"#;
        let v: SubscribeEvent = serde_json::from_str(line).unwrap();
        assert_eq!(
            v,
            SubscribeEvent::AgentRemoved {
                target: "process:48213".to_string(),
                reason: RemovalReason::Rekey,
                to: Some("iterm2:D2DA6A1F".to_string()),
            }
        );
        let s = serde_json::to_string(&v).unwrap();
        assert!(s.contains(r#""reason":"rekey""#), "got {s}");
        assert!(s.contains(r#""to":"iterm2:D2DA6A1F""#), "got {s}");
        let back: SubscribeEvent = serde_json::from_str(&s).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn agent_removed_without_to_omits_it_on_the_wire() {
        // §4.2: only `rekey` carries `to`; the other reasons leave it out.
        let event = SubscribeEvent::AgentRemoved {
            target: "t".to_string(),
            reason: RemovalReason::Prune,
            to: None,
        };
        let s = serde_json::to_string(&event).unwrap();
        assert!(!s.contains(r#""to""#), "got {s}");
    }

    // ---- terminal operations and conversations (§4.2) ----

    #[test]
    fn focus_request_and_response_match_the_wire_examples() {
        let req: Request = serde_json::from_str(r#"{"cmd":"focus","target":"iterm2:UUID-1"}"#).unwrap();
        assert_eq!(req, Request::Focus { target: "iterm2:UUID-1".into() });
        let resp = FocusResponse { ok: true, focus: FocusOutcome::Focused, message: None };
        assert_eq!(
            serde_json::to_string(&resp).unwrap(),
            r#"{"ok":true,"focus":"focused","message":null}"#
        );
        let parsed: FocusResponse =
            serde_json::from_str(r#"{"ok":true,"focus":"not_jumpable","message":"m"}"#).unwrap();
        assert_eq!(parsed.focus, FocusOutcome::NotJumpable);
        let future: FocusResponse = serde_json::from_str(r#"{"ok":true,"focus":"teleported"}"#).unwrap();
        assert_eq!(future.focus, FocusOutcome::Unknown);
    }

    #[test]
    fn focused_response_always_carries_target_and_permission_denied() {
        assert_eq!(serde_json::to_string(&Request::Focused).unwrap(), r#"{"cmd":"focused"}"#);
        let resp = FocusedResponse { ok: true, target: None, permission_denied: true };
        assert_eq!(
            serde_json::to_string(&resp).unwrap(),
            r#"{"ok":true,"target":null,"permission_denied":true}"#
        );
    }

    #[test]
    fn open_resume_window_request_matches_the_wire_example_and_fork_defaults_to_false() {
        let req: Request = serde_json::from_str(
            r#"{"cmd":"open_resume_window","cwd":"/Users/example/p","session_id":"S","terminal":"apple-terminal","fork":true}"#,
        )
        .unwrap();
        assert_eq!(
            req,
            Request::OpenResumeWindow {
                cwd: "/Users/example/p".into(),
                session_id: "S".into(),
                terminal: TerminalKind::AppleTerminal,
                fork: true,
            }
        );
        let without_fork: Request = serde_json::from_str(
            r#"{"cmd":"open_resume_window","cwd":"/p","session_id":"S","terminal":"ghostty"}"#,
        )
        .unwrap();
        assert!(matches!(without_fork, Request::OpenResumeWindow { fork: false, .. }));
        assert!(
            serde_json::from_str::<Request>(
                r#"{"cmd":"open_resume_window","cwd":"/p","session_id":"S","terminal":"tmux"}"#
            )
            .is_err()
        );
        let resp = ResumeResponse { ok: true, resume: ResumeOutcome::Opened, message: None };
        assert_eq!(
            serde_json::to_string(&resp).unwrap(),
            r#"{"ok":true,"resume":"opened","message":null}"#
        );
    }

    #[test]
    fn terminal_kind_parses_the_three_wire_values() {
        assert_eq!(TerminalKind::parse("iterm2"), Some(TerminalKind::Iterm2));
        assert_eq!(TerminalKind::parse("apple-terminal"), Some(TerminalKind::AppleTerminal));
        assert_eq!(TerminalKind::parse("ghostty"), Some(TerminalKind::Ghostty));
        assert_eq!(TerminalKind::parse("tmux"), None);
    }

    #[test]
    fn doctor_response_carries_info_as_its_own_status() {
        let resp = DoctorResponse {
            ok: true,
            checks: vec![DoctorCheck {
                id: "tcc_ghostty".into(),
                status: CheckStatus::Info,
                summary: "Ghostty is not running; Automation permission not checked".into(),
                hint: None,
            }],
        };
        assert_eq!(
            serde_json::to_string(&resp).unwrap(),
            r#"{"ok":true,"checks":[{"id":"tcc_ghostty","status":"info","summary":"Ghostty is not running; Automation permission not checked","hint":null}]}"#
        );
    }

    #[test]
    fn conversations_requests_match_the_wire_examples() {
        let search: Request = serde_json::from_str(r#"{"cmd":"conversations_search","query":"rust"}"#).unwrap();
        assert_eq!(search, Request::ConversationsSearch { query: "rust".into() });
        let browse: Request = serde_json::from_str(r#"{"cmd":"conversations_search"}"#).unwrap();
        assert_eq!(browse, Request::ConversationsSearch { query: String::new() });
        let show: Request = serde_json::from_str(r#"{"cmd":"conversations_show","session_id":"S"}"#).unwrap();
        assert_eq!(show, Request::ConversationsShow { session_id: "S".into() });
        assert_eq!(
            serde_json::to_string(&Request::ConversationsIndex).unwrap(),
            r#"{"cmd":"conversations_index"}"#
        );
    }

    #[test]
    fn search_result_excerpt_is_omitted_when_absent_and_round_trips_when_present() {
        let without = ConversationSummary {
            session_id: "s1".into(),
            cwd: Some("/Users/example/demo".into()),
            title: Some("t".into()),
            updated_at: 100,
            live: false,
            last_prompt: Some("p".into()),
            excerpt: None,
        };
        let wire = serde_json::to_string(&without).unwrap();
        assert_eq!(
            wire,
            r#"{"session_id":"s1","cwd":"/Users/example/demo","title":"t","updated_at":100,"live":false,"last_prompt":"p"}"#,
            "browse and a match without an excerpt keep the six-field shape"
        );
        assert_eq!(serde_json::from_str::<ConversationSummary>(&wire).unwrap(), without);

        let with = ConversationSummary {
            excerpt: Some("\u{2026}the needle here".into()),
            ..without
        };
        let wire = serde_json::to_string(&with).unwrap();
        assert!(
            wire.ends_with("\"last_prompt\":\"p\",\"excerpt\":\"\u{2026}the needle here\"}"),
            "{wire}"
        );
        assert_eq!(serde_json::from_str::<ConversationSummary>(&wire).unwrap(), with);
    }

    #[test]
    fn search_response_from_an_older_daemon_without_excerpt_decodes() {
        let line = r#"{"ok":true,"conversations":[{"session_id":"s1","cwd":null,"title":null,"updated_at":1,"live":true,"last_prompt":null}]}"#;
        let resp: ConversationsSearchResponse = serde_json::from_str(line).unwrap();
        assert_eq!(resp.conversations[0].excerpt, None);
    }

    #[test]
    fn show_response_without_a_conversation_is_null() {
        let resp = ConversationsShowResponse { ok: true, conversation: None };
        assert_eq!(serde_json::to_string(&resp).unwrap(), r#"{"ok":true,"conversation":null}"#);
    }

    #[test]
    fn index_events_keep_the_index_json_line_shapes() {
        let lines = [
            (IndexEvent::Start { total: 3, full_build: true }, r#"{"event":"start","total":3,"full_build":true}"#),
            (IndexEvent::Progress { done: 1, total: 3 }, r#"{"event":"progress","done":1,"total":3}"#),
            (IndexEvent::Done { indexed: 3, removed: 0 }, r#"{"event":"done","indexed":3,"removed":0}"#),
            (IndexEvent::Error { message: "m".into() }, r#"{"event":"error","message":"m"}"#),
        ];
        for (event, wire) in lines {
            assert_eq!(serde_json::to_string(&event).unwrap(), wire);
        }
    }
}
