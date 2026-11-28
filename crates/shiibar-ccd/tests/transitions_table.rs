//! Table-driven test mirroring DESIGN.md §3.4 exactly: one case per cell of
//! the transition table (event × current state), with the status column and
//! the `unreviewed` flag column asserted independently (§3.4: "the status
//! column and the flag column are independent"). This does not touch any
//! socket or filesystem — `transitions::apply_report` / `apply_seen` are
//! pure functions.
//!
//! The table does not depend on the kind of target (§3.4 preamble): a
//! session in a terminal shiibar can't drive (`process:<pid>`) and a Ghostty
//! session (`ghostty:<tty path>`) go through the same cells as any other
//! target. `assert_row` therefore runs every row once per entry of
//! `TABLE_TARGETS`, and `every_cell_is_independent_of_the_target_kind`
//! checks the whole outcome (status, flag, and every attribute) against the
//! generic target for each of them.

use shiibar_ccd::state::AgentEntry;
use shiibar_ccd::transitions::{Outcome, apply_report, apply_seen};
use shiibar_ccd::report::ReportPayload;
use shiibar_cc_proto::{HookEvent, NotificationType, SessionStartSource, Status};

const NOW: i64 = 1_000_000;

/// The targets every table row is exercised with: the generic target the
/// table's expectations were written against, a session in a terminal
/// shiibar can't drive, and a Ghostty session (§2). Real hook reports carry
/// a pid (§4.1/§4.2); the transition functions never read it, so the
/// generic target keeps the payload without one.
const TABLE_TARGETS: [(&str, Option<u32>); 3] = [
    ("t", None),
    ("process:48213", Some(48213)),
    ("ghostty:/dev/ttys005", Some(48214)),
];

fn base_payload(event: HookEvent) -> ReportPayload {
    ReportPayload {
        event,
        target: Some("t".into()),
        session_id: "s-new".into(),
        cwd: "/new".into(),
        transcript_path: None,
        ts: 12345,
        source: None,
        notification_type: None,
        message: None,
        prompt: None,
        background_tasks: None,
        last_assistant_message: None,
        pid: None,
    }
}

fn existing(status: Status, unreviewed: bool) -> AgentEntry {
    AgentEntry {
        target: "t".into(),
        status,
        unreviewed,
        session_id: "s-old".into(),
        cwd: "/old".into(),
        since: 500,
        last_seen: 500,
        task: Some("old task".into()),
        message: if status == Status::Waiting {
            Some("old reason".into())
        } else {
            None
        },
        last_assistant_message: if status == Status::Idle {
            Some("old reply".into())
        } else {
            None
        },
        created_at: 100,
        last_report_at: 400,
        pid: None,
    }
}

/// What a table cell says should happen to *status* (the flag column is
/// asserted separately, see the `flag behavior` tests below each row).
#[derive(Debug, Clone, Copy)]
enum Cell {
    /// "ignore": unregistered target, event produces no entry at all.
    Ignore,
    /// "register(x, flag)": unregistered target becomes a fresh entry with
    /// status x and `unreviewed` == flag (§3.4: registration cells obey the
    /// flag column too — Notification(waiting-inducing) and Stop(empty)
    /// register already-unreviewed, everything else registers clear).
    Register(Status, bool),
    /// A registered entry's resulting status (covers both "—" cells, where
    /// this equals the starting status, and real transitions).
    ToStatus(Status),
    /// "remove": registered entry is deleted.
    Removed,
}

/// Run one event across the 4 starting points a table row has (unregistered
/// / working / waiting / idle) and assert the *status* column against
/// `cells` in that order, once for each target in `TABLE_TARGETS` (the
/// expected cells are the same for every target, §3.4). Starting
/// `unreviewed` is fixed at `false` here — the flag column has its own
/// dedicated assertions per row.
fn assert_row(label: &str, build: impl Fn(&mut ReportPayload), cells: [Cell; 4]) {
    let starts: [Option<Status>; 4] = [
        None,
        Some(Status::Working),
        Some(Status::Waiting),
        Some(Status::Idle),
    ];

    for (target, pid) in TABLE_TARGETS {
        for (start, cell) in starts.into_iter().zip(cells) {
            let mut payload = base_payload(HookEvent::SessionStart); // overwritten by `build`
            build(&mut payload);
            payload.target = Some(target.into());
            payload.pid = pid;
            let existing_entry = start.map(|s| {
                let mut e = existing(s, false);
                e.target = target.into();
                e
            });
            let outcome = apply_report(existing_entry.as_ref(), &payload, NOW);
            let case = format!("{label} / target={target} / start={start:?}");

            match cell {
                Cell::Ignore => {
                    assert_eq!(outcome, Outcome::Ignored, "{case}: expected ignore (Ignored)");
                }
                Cell::Register(expected, expected_flag) => {
                    let Outcome::Updated { entry, previous } = outcome else {
                        panic!("{case}: expected Updated (register), got {outcome:?}");
                    };
                    assert!(previous.is_none(), "{case}: register must have no previous entry");
                    assert_eq!(entry.target, target, "{case}: registered under the report's target");
                    assert_eq!(entry.status, expected, "{case}: registered status");
                    assert_eq!(
                        entry.unreviewed, expected_flag,
                        "{case}: unreviewed flag on fresh registration"
                    );
                    assert_eq!(entry.since, NOW, "{case}: since on fresh registration");
                    assert_eq!(entry.last_seen, NOW, "{case}: last_seen on fresh registration");
                    // §3.6/M5 T9: a hook-report registration sets both new
                    // timestamps to `now`.
                    assert_eq!(entry.created_at, NOW, "{case}: created_at on fresh registration");
                    assert_eq!(entry.last_report_at, NOW, "{case}: last_report_at on fresh registration");
                }
                Cell::ToStatus(expected) => {
                    let Outcome::Updated { entry, previous } = outcome else {
                        panic!("{case}: expected Updated, got {outcome:?}");
                    };
                    let previous = previous.unwrap_or_else(|| panic!("{case}: expected a previous entry"));
                    assert_eq!(entry.status, expected, "{case}: resulting status");
                    assert_eq!(entry.target, target, "{case}: a report never changes the target");
                    // §3.6: session_id / cwd / last_seen always overwrite.
                    assert_eq!(entry.session_id, "s-new", "{case}: session_id must overwrite");
                    assert_eq!(entry.cwd, "/new", "{case}: cwd must overwrite");
                    assert_eq!(entry.last_seen, NOW, "{case}: last_seen always bumped by report");
                    // M5 T9: every hook report reaching a registered entry bumps
                    // `last_report_at`, same as `last_seen` — even a same-value
                    // ("—") cell. `created_at` never moves once set.
                    assert_eq!(entry.last_report_at, NOW, "{case}: last_report_at always bumped by report");
                    assert_eq!(entry.created_at, previous.created_at, "{case}: created_at must never move");
                    // §3.4: since only moves on an actual value change.
                    if previous.status == expected {
                        assert_eq!(
                            entry.since, previous.since,
                            "{case}: same-value transition must preserve `since`"
                        );
                    } else {
                        assert_eq!(entry.since, NOW, "{case}: real transition bumps `since`");
                    }
                }
                Cell::Removed => {
                    let Outcome::Removed { previous } = outcome else {
                        panic!("{case}: expected Removed (remove), got {outcome:?}");
                    };
                    assert_eq!(
                        previous.status,
                        start.expect("Removed only applies to registered starts"),
                        "{case}: removed entry's last-known status"
                    );
                    assert_eq!(previous.target, target, "{case}: removed entry's target");
                }
            }
        }
    }
}

// ---------------------------------------------------------------------
// SessionStart
// ---------------------------------------------------------------------

#[test]
fn session_start_startup_clear_resume_always_idle() {
    for source in [
        SessionStartSource::Startup,
        SessionStartSource::Clear,
        SessionStartSource::Resume,
        SessionStartSource::Other,
    ] {
        assert_row(
            &format!("SessionStart(source={source:?})"),
            |p| {
                p.event = HookEvent::SessionStart;
                p.source = Some(source);
            },
            [
                Cell::Register(Status::Idle, false),
                Cell::ToStatus(Status::Idle),
                Cell::ToStatus(Status::Idle),
                Cell::ToStatus(Status::Idle),
            ],
        );
    }
}

#[test]
fn session_start_non_compact_always_lowers_the_flag() {
    for start in [Status::Working, Status::Waiting, Status::Idle] {
        let prev = existing(start, true);
        let mut p = base_payload(HookEvent::SessionStart);
        p.source = Some(SessionStartSource::Startup);
        let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
            panic!("expected Updated");
        };
        assert!(!entry.unreviewed, "SessionStart(startup) from {start:?}+unreviewed must clear the flag");
    }

    let Outcome::Updated { entry, .. } = apply_report(None, &{
        let mut p = base_payload(HookEvent::SessionStart);
        p.source = Some(SessionStartSource::Startup);
        p
    }, NOW) else {
        panic!("expected Updated (register)");
    };
    assert!(!entry.unreviewed, "a freshly registered idle has no flag");
}

#[test]
fn session_start_missing_source_behaves_like_startup() {
    // §3.4 supplement (missing/unknown field defaults): "a SessionStart
    // missing its `source` (or carrying an unknown one) is the same as
    // startup (idle)" — so the whole startup row applies: register idle,
    // force idle from every state, and lower the flag.
    assert_row(
        "SessionStart(missing source)",
        |p| {
            p.event = HookEvent::SessionStart;
            p.source = None;
        },
        [
            Cell::Register(Status::Idle, false),
            Cell::ToStatus(Status::Idle),
            Cell::ToStatus(Status::Idle),
            Cell::ToStatus(Status::Idle),
        ],
    );

    // Flag column of the startup row ("lower") must apply too.
    for start in [Status::Working, Status::Waiting, Status::Idle] {
        let prev = existing(start, true);
        let p = base_payload(HookEvent::SessionStart); // source stays None
        let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
            panic!("expected Updated");
        };
        assert!(
            !entry.unreviewed,
            "SessionStart(missing source) from {start:?}+unreviewed must clear the flag"
        );
    }
}

#[test]
fn session_start_compact_is_ignored_and_never_forces_idle() {
    assert_row(
        "SessionStart(source=compact)",
        |p| {
            p.event = HookEvent::SessionStart;
            p.source = Some(SessionStartSource::Compact);
        },
        [
            Cell::Ignore,
            Cell::ToStatus(Status::Working),
            Cell::ToStatus(Status::Waiting),
            Cell::ToStatus(Status::Idle),
        ],
    );
}

#[test]
fn session_start_compact_never_touches_the_flag() {
    for start in [Status::Working, Status::Waiting, Status::Idle] {
        for starting_flag in [false, true] {
            let prev = existing(start, starting_flag);
            let mut p = base_payload(HookEvent::SessionStart);
            p.source = Some(SessionStartSource::Compact);
            let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
                panic!("expected Updated (no-op passthrough)");
            };
            assert_eq!(
                entry.unreviewed, starting_flag,
                "compact must never touch the flag (start={start:?}, flag={starting_flag})"
            );
        }
    }
}

// ---------------------------------------------------------------------
// UserPromptSubmit
// ---------------------------------------------------------------------

#[test]
fn user_prompt_submit_always_working() {
    assert_row(
        "UserPromptSubmit",
        |p| {
            p.event = HookEvent::UserPromptSubmit;
            p.prompt = Some("do the thing".into());
        },
        [
            Cell::Register(Status::Working, false),
            Cell::ToStatus(Status::Working),
            Cell::ToStatus(Status::Working),
            Cell::ToStatus(Status::Working),
        ],
    );
}

#[test]
fn user_prompt_submit_always_lowers_the_flag() {
    for start in [Status::Working, Status::Waiting, Status::Idle] {
        let prev = existing(start, true);
        let mut p = base_payload(HookEvent::UserPromptSubmit);
        p.prompt = Some("do the thing".into());
        let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
            panic!("expected Updated");
        };
        assert!(!entry.unreviewed, "UserPromptSubmit from {start:?}+unreviewed must clear the flag");
    }
}

// ---------------------------------------------------------------------
// PostToolUse / PostToolUseFailure
// ---------------------------------------------------------------------

#[test]
fn post_tool_use_only_releases_waiting() {
    for event in [HookEvent::PostToolUse, HookEvent::PostToolUseFailure] {
        assert_row(
            &format!("{event:?}"),
            |p| p.event = event,
            [
                Cell::Register(Status::Working, false),
                Cell::ToStatus(Status::Working),
                Cell::ToStatus(Status::Working),
                Cell::ToStatus(Status::Idle),
            ],
        );
    }
}

#[test]
fn post_tool_use_lowers_the_flag_only_when_it_actually_releases_waiting() {
    for event in [HookEvent::PostToolUse, HookEvent::PostToolUseFailure] {
        // waiting -> working: releases, flag forced down.
        let waiting = existing(Status::Waiting, true);
        let p = { let mut p = base_payload(event); p.event = event; p };
        let Outcome::Updated { entry, .. } = apply_report(Some(&waiting), &p, NOW) else {
            panic!("expected Updated");
        };
        assert_eq!(entry.status, Status::Working);
        assert!(!entry.unreviewed, "{event:?}: waiting->working must clear the flag");

        // idle+unreviewed (a completed-but-unseen entry): PostToolUse
        // doesn't apply to idle at all ("—"), so the flag must survive.
        let idle = existing(Status::Idle, true);
        let Outcome::Updated { entry, .. } = apply_report(Some(&idle), &p, NOW) else {
            panic!("expected Updated (no-op passthrough)");
        };
        assert_eq!(entry.status, Status::Idle);
        assert!(entry.unreviewed, "{event:?}: idle is untouched, flag must survive");
    }
}

// ---------------------------------------------------------------------
// Notification
// ---------------------------------------------------------------------

#[test]
fn notification_waiting_inducing_types_always_waiting() {
    for nt in [
        NotificationType::PermissionPrompt,
        NotificationType::AgentNeedsInput,
        NotificationType::ElicitationDialog,
        NotificationType::Unknown,
    ] {
        assert_row(
            &format!("Notification({nt:?})"),
            |p| {
                p.event = HookEvent::Notification;
                p.notification_type = Some(nt);
                p.message = Some("please confirm".into());
            },
            [
                Cell::Register(Status::Waiting, true),
                Cell::ToStatus(Status::Waiting),
                Cell::ToStatus(Status::Waiting),
                Cell::ToStatus(Status::Waiting),
            ],
        );
    }
}

#[test]
fn notification_missing_notification_type_behaves_like_unknown() {
    assert_row(
        "Notification(missing notification_type)",
        |p| {
            p.event = HookEvent::Notification;
            p.notification_type = None;
        },
        [
            Cell::Register(Status::Waiting, true),
            Cell::ToStatus(Status::Waiting),
            Cell::ToStatus(Status::Waiting),
            Cell::ToStatus(Status::Waiting),
        ],
    );
}

#[test]
fn notification_waiting_inducing_always_raises_the_flag_even_from_waiting_to_waiting() {
    // `None` is included per the §3.4 supplement: "a Notification missing
    // `notification_type` is the same as unknown (waiting)" — unknown falls
    // to waiting and raises the flag (prefer a false alarm over a miss).
    for nt in [
        Some(NotificationType::PermissionPrompt),
        Some(NotificationType::AgentNeedsInput),
        Some(NotificationType::ElicitationDialog),
        Some(NotificationType::Unknown),
        None,
    ] {
        for (start, starting_flag) in [
            (Status::Working, false),
            (Status::Idle, false),
            (Status::Waiting, false),
            (Status::Waiting, true), // already waiting+seen: a new request re-raises it
        ] {
            let prev = existing(start, starting_flag);
            let mut p = base_payload(HookEvent::Notification);
            p.notification_type = nt;
            p.message = Some("please confirm again".into());
            let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
                panic!("expected Updated");
            };
            assert!(
                entry.unreviewed,
                "{nt:?} from {start:?}(flag={starting_flag}) must (re-)raise the flag"
            );
            assert_eq!(entry.message.as_deref(), Some("please confirm again"));
        }
    }
}

#[test]
fn notification_idle_prompt_is_fully_ignored() {
    assert_row(
        "Notification(idle_prompt)",
        |p| {
            p.event = HookEvent::Notification;
            p.notification_type = Some(NotificationType::IdlePrompt);
        },
        [
            Cell::Ignore,
            Cell::ToStatus(Status::Working),
            Cell::ToStatus(Status::Waiting),
            Cell::ToStatus(Status::Idle),
        ],
    );
}

#[test]
fn notification_idle_prompt_never_touches_the_flag() {
    for start in [Status::Working, Status::Waiting, Status::Idle] {
        for starting_flag in [false, true] {
            let prev = existing(start, starting_flag);
            let mut p = base_payload(HookEvent::Notification);
            p.notification_type = Some(NotificationType::IdlePrompt);
            let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
                panic!("expected Updated (no-op passthrough)");
            };
            assert_eq!(entry.status, start);
            assert_eq!(entry.unreviewed, starting_flag);
        }
    }
}

#[test]
fn notification_ignored_family_never_changes_status_or_flag() {
    for nt in [
        NotificationType::AuthSuccess,
        NotificationType::ElicitationComplete,
        NotificationType::ElicitationResponse,
        NotificationType::AgentCompleted,
    ] {
        assert_row(
            &format!("Notification({nt:?})"),
            |p| {
                p.event = HookEvent::Notification;
                p.notification_type = Some(nt);
            },
            [
                Cell::Ignore,
                Cell::ToStatus(Status::Working),
                Cell::ToStatus(Status::Waiting),
                Cell::ToStatus(Status::Idle),
            ],
        );

        for start in [Status::Working, Status::Waiting, Status::Idle] {
            let prev = existing(start, true);
            let mut p = base_payload(HookEvent::Notification);
            p.notification_type = Some(nt);
            let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
                panic!("expected Updated (no-op passthrough)");
            };
            assert!(entry.unreviewed, "{nt:?}: ignored family must never touch the flag");
        }
    }
}

// ---------------------------------------------------------------------
// Stop
// ---------------------------------------------------------------------

#[test]
fn stop_with_background_tasks_always_working() {
    assert_row(
        "Stop(background_tasks non-empty)",
        |p| {
            p.event = HookEvent::Stop;
            p.background_tasks = Some(vec![serde_json::json!({"id": "1", "status": "running"})]);
        },
        [
            Cell::Register(Status::Working, false),
            Cell::ToStatus(Status::Working),
            Cell::ToStatus(Status::Working),
            Cell::ToStatus(Status::Working),
        ],
    );
}

#[test]
fn stop_with_background_tasks_always_lowers_the_flag() {
    for start in [Status::Working, Status::Waiting, Status::Idle] {
        let prev = existing(start, true);
        let mut p = base_payload(HookEvent::Stop);
        p.background_tasks = Some(vec![serde_json::json!({"id": "1", "status": "running"})]);
        let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
            panic!("expected Updated");
        };
        assert!(!entry.unreviewed, "Stop(bg residual) from {start:?}+unreviewed must clear the flag");
    }
}

#[test]
fn stop_without_background_tasks_always_idle() {
    for background_tasks in [None, Some(vec![])] {
        assert_row(
            &format!("Stop(background_tasks={background_tasks:?})"),
            |p| {
                p.event = HookEvent::Stop;
                p.background_tasks = background_tasks.clone();
            },
            [
                Cell::Register(Status::Idle, true),
                Cell::ToStatus(Status::Idle),
                Cell::ToStatus(Status::Idle),
                Cell::ToStatus(Status::Idle),
            ],
        );
    }
}

#[test]
fn stop_without_background_tasks_always_raises_the_flag_even_idle_to_idle() {
    for background_tasks in [None, Some(vec![])] {
        for (start, starting_flag) in [
            (Status::Working, false),
            (Status::Waiting, false),
            (Status::Idle, false),
            (Status::Idle, true),
        ] {
            let prev = existing(start, starting_flag);
            let mut p = base_payload(HookEvent::Stop);
            p.background_tasks = background_tasks.clone();
            let Outcome::Updated { entry, .. } = apply_report(Some(&prev), &p, NOW) else {
                panic!("expected Updated");
            };
            assert!(
                entry.unreviewed,
                "Stop(empty) from {start:?}(flag={starting_flag}) must (re-)raise the flag"
            );
        }
    }
}

// ---------------------------------------------------------------------
// SessionEnd
// ---------------------------------------------------------------------

#[test]
fn session_end_deletes_registered_and_ignores_unregistered() {
    assert_row(
        "SessionEnd",
        |p| p.event = HookEvent::SessionEnd,
        [Cell::Ignore, Cell::Removed, Cell::Removed, Cell::Removed],
    );
}

// ---------------------------------------------------------------------
// seen (not a `report` event, exercised directly against `apply_seen`)
// ---------------------------------------------------------------------

#[test]
fn seen_lowers_the_flag_without_touching_status_and_is_a_no_op_when_already_clear() {
    assert_eq!(apply_seen(None, NOW), Outcome::Ignored, "unregistered: ignore");

    for status in [Status::Working, Status::Waiting, Status::Idle] {
        // Already clear: no observable effect (§3.4 "—").
        let clear = existing(status, false);
        assert_eq!(
            apply_seen(Some(&clear), NOW),
            Outcome::Ignored,
            "{status:?}: seen with no flag set is a no-op"
        );

        // Flag set: lowered, status/since untouched, last_seen untouched
        // (seen is deliberately not a `last_seen`-bumping event, §3.6).
        let flagged = existing(status, true);
        let Outcome::Updated { entry, previous } = apply_seen(Some(&flagged), NOW) else {
            panic!("{status:?}: expected seen to lower the flag");
        };
        let previous = previous.unwrap();
        assert_eq!(previous.status, status);
        assert_eq!(entry.status, status, "seen never changes status");
        assert!(!entry.unreviewed);
        assert_eq!(entry.since, flagged.since, "seen never bumps since");
        assert_eq!(entry.last_seen, flagged.last_seen, "seen never bumps last_seen");
    }
}

// --- Targeted attribute-rule tests (§3.6), beyond pure status/flag cells ---

#[test]
fn leaving_waiting_clears_message() {
    let waiting = existing(Status::Waiting, false);
    assert_eq!(waiting.message.as_deref(), Some("old reason"));

    let mut p = base_payload(HookEvent::PostToolUse);
    p.event = HookEvent::PostToolUse;
    let Outcome::Updated { entry, .. } = apply_report(Some(&waiting), &p, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.status, Status::Working);
    assert_eq!(entry.message, None, "message must be cleared on leaving waiting");
}

#[test]
fn task_persists_across_status_changes_and_only_user_prompt_submit_updates_it() {
    let idle = existing(Status::Idle, false);
    assert_eq!(idle.task.as_deref(), Some("old task"));

    let mut p = base_payload(HookEvent::Stop);
    p.background_tasks = None;
    let Outcome::Updated { entry, .. } = apply_report(Some(&idle), &p, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.task.as_deref(), Some("old task"), "Stop must not touch task");

    let mut p2 = base_payload(HookEvent::UserPromptSubmit);
    p2.prompt = Some("new task".into());
    let Outcome::Updated { entry, .. } = apply_report(Some(&idle), &p2, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.task.as_deref(), Some("new task"));
}

// --- last_assistant_message set/clear (§3.6, M5 T4) ---

#[test]
fn stop_without_background_tasks_stores_last_assistant_message() {
    let working = existing(Status::Working, false);
    assert_eq!(working.last_assistant_message, None);

    let mut p = base_payload(HookEvent::Stop);
    p.background_tasks = None;
    p.last_assistant_message = Some("Done. All 54 tests pass.".into());
    let Outcome::Updated { entry, .. } = apply_report(Some(&working), &p, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.status, Status::Idle);
    assert_eq!(
        entry.last_assistant_message.as_deref(),
        Some("Done. All 54 tests pass.")
    );
}

#[test]
fn stop_with_background_tasks_never_stores_last_assistant_message_even_though_the_report_carries_one() {
    // A Stop report always carries `last_assistant_message` when Claude
    // Code sends one (real fixtures/stop_with_background_tasks.json has it
    // too), but §3.6 only stores it on the empty-background_tasks (idle)
    // branch — the has-background_tasks (working) branch must not store it,
    // relying on the "clear on transition to working" rule instead.
    let idle = existing(Status::Idle, false);
    let mut p = base_payload(HookEvent::Stop);
    p.background_tasks = Some(vec![serde_json::json!({"id": "1", "status": "running"})]);
    p.last_assistant_message = Some("Started a background task.".into());
    let Outcome::Updated { entry, .. } = apply_report(Some(&idle), &p, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.status, Status::Working);
    assert_eq!(entry.last_assistant_message, None);
}

#[test]
fn transitioning_to_working_clears_last_assistant_message() {
    let idle_with_reply = {
        let mut e = existing(Status::Idle, false);
        e.last_assistant_message = Some("Done. All 54 tests pass.".into());
        e
    };

    let mut p = base_payload(HookEvent::UserPromptSubmit);
    p.prompt = Some("do the next thing".into());
    let Outcome::Updated { entry, .. } = apply_report(Some(&idle_with_reply), &p, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.status, Status::Working);
    assert_eq!(
        entry.last_assistant_message, None,
        "last_assistant_message must be cleared on transition to working"
    );
}

#[test]
fn last_assistant_message_survives_a_transition_that_is_not_to_working() {
    // §3.6: the field is cleared only on a transition to `working` — a
    // completed session receiving a new waiting-inducing Notification
    // (idle -> waiting) must not lose it.
    let idle_with_reply = {
        let mut e = existing(Status::Idle, false);
        e.last_assistant_message = Some("Done. All 54 tests pass.".into());
        e
    };

    let mut p = base_payload(HookEvent::Notification);
    p.notification_type = Some(NotificationType::PermissionPrompt);
    p.message = Some("please confirm".into());
    let Outcome::Updated { entry, .. } = apply_report(Some(&idle_with_reply), &p, NOW) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.status, Status::Waiting);
    assert_eq!(
        entry.last_assistant_message.as_deref(),
        Some("Done. All 54 tests pass.")
    );
}

#[test]
fn stop_without_background_tasks_registers_an_unregistered_target_with_last_assistant_message() {
    let mut p = base_payload(HookEvent::Stop);
    p.background_tasks = None;
    p.last_assistant_message = Some("Here is the file list.".into());
    let Outcome::Updated { entry, previous } = apply_report(None, &p, NOW) else {
        panic!("expected Updated (register)");
    };
    assert!(previous.is_none());
    assert_eq!(entry.status, Status::Idle);
    assert_eq!(entry.last_assistant_message.as_deref(), Some("Here is the file list."));
}

// --- created_at / last_report_at (§3.6, M5 T9) ---

#[test]
fn registration_sets_created_at_and_it_survives_every_later_report_unchanged() {
    let mut p = base_payload(HookEvent::UserPromptSubmit);
    p.prompt = Some("first prompt".into());
    let Outcome::Updated { entry: registered, .. } = apply_report(None, &p, 1_000) else {
        panic!("expected Updated (register)");
    };
    assert_eq!(registered.created_at, 1_000, "created_at is set at registration");

    // A later report, of a different event kind, at a much later time.
    let mut p2 = base_payload(HookEvent::PostToolUse);
    let Outcome::Updated { entry: after_second_report, .. } = apply_report(Some(&registered), &p2, 5_000) else {
        panic!("expected Updated");
    };
    assert_eq!(
        after_second_report.created_at, 1_000,
        "created_at must never change once an entry is registered"
    );

    // And yet another, to be sure it's not a one-time survival.
    p2.event = HookEvent::Stop;
    p2.background_tasks = None;
    let Outcome::Updated { entry: after_third_report, .. } =
        apply_report(Some(&after_second_report), &p2, 9_000)
    else {
        panic!("expected Updated");
    };
    assert_eq!(after_third_report.created_at, 1_000, "created_at still unchanged");
}

#[test]
fn last_report_at_bumps_on_every_hook_report_regardless_of_status_change() {
    let existing = existing(Status::Idle, false); // created_at=100, last_report_at=400
    assert_eq!(existing.last_report_at, 400);

    // SessionStart(startup) from idle is a same-value ("—") cell for
    // status, but must still bump last_report_at like any other report.
    let mut p = base_payload(HookEvent::SessionStart);
    p.source = Some(SessionStartSource::Startup);
    let Outcome::Updated { entry, .. } = apply_report(Some(&existing), &p, 7_000) else {
        panic!("expected Updated");
    };
    assert_eq!(entry.status, Status::Idle, "sanity: same-value transition");
    assert_eq!(entry.last_report_at, 7_000, "last_report_at bumps even on a same-value cell");
    assert_eq!(entry.created_at, existing.created_at, "created_at untouched");
}

// --- Independence from the target kind (§3.4 preamble, §2) ---

/// Every payload variant a §3.4 row distinguishes, labelled for failure
/// messages.
fn every_row_variant() -> Vec<(String, ReportPayload)> {
    let mut variants = Vec::new();
    for source in [
        None,
        Some(SessionStartSource::Startup),
        Some(SessionStartSource::Clear),
        Some(SessionStartSource::Resume),
        Some(SessionStartSource::Compact),
        Some(SessionStartSource::Other),
    ] {
        let mut p = base_payload(HookEvent::SessionStart);
        p.source = source;
        variants.push((format!("SessionStart(source={source:?})"), p));
    }
    let mut p = base_payload(HookEvent::UserPromptSubmit);
    p.prompt = Some("do the thing".into());
    variants.push(("UserPromptSubmit".to_string(), p));
    for event in [HookEvent::PostToolUse, HookEvent::PostToolUseFailure] {
        variants.push((format!("{event:?}"), base_payload(event)));
    }
    for nt in [
        None,
        Some(NotificationType::PermissionPrompt),
        Some(NotificationType::AgentNeedsInput),
        Some(NotificationType::ElicitationDialog),
        Some(NotificationType::Unknown),
        Some(NotificationType::IdlePrompt),
        Some(NotificationType::AuthSuccess),
        Some(NotificationType::ElicitationComplete),
        Some(NotificationType::ElicitationResponse),
        Some(NotificationType::AgentCompleted),
    ] {
        let mut p = base_payload(HookEvent::Notification);
        p.notification_type = nt;
        p.message = Some("please confirm".into());
        variants.push((format!("Notification({nt:?})"), p));
    }
    for background_tasks in [
        None,
        Some(vec![]),
        Some(vec![serde_json::json!({"id": "1", "status": "running"})]),
    ] {
        let mut p = base_payload(HookEvent::Stop);
        p.background_tasks = background_tasks.clone();
        p.last_assistant_message = Some("Done.".into());
        variants.push((format!("Stop(background_tasks={background_tasks:?})"), p));
    }
    variants.push(("SessionEnd".to_string(), base_payload(HookEvent::SessionEnd)));
    variants
}

/// Every starting point a table cell distinguishes: unregistered, and each
/// status with the flag down and up.
fn every_start() -> Vec<Option<(Status, bool)>> {
    let mut starts = vec![None];
    for status in [Status::Working, Status::Waiting, Status::Idle] {
        for flag in [false, true] {
            starts.push(Some((status, flag)));
        }
    }
    starts
}

/// Rewrite the target in an outcome to the generic one, so outcomes for
/// different targets can be compared field by field.
fn with_generic_target(outcome: Outcome) -> Outcome {
    let generic = |mut e: AgentEntry| {
        e.target = "t".into();
        e
    };
    match outcome {
        Outcome::Ignored => Outcome::Ignored,
        Outcome::Removed { previous } => Outcome::Removed {
            previous: generic(previous),
        },
        Outcome::Updated { entry, previous } => Outcome::Updated {
            entry: generic(entry),
            previous: previous.map(generic),
        },
    }
}

#[test]
fn every_cell_is_independent_of_the_target_kind() {
    // §3.4 preamble: the table applies regardless of the target kind, so a
    // `process:` or `ghostty:` target must produce exactly the outcome of
    // the generic target in every cell — status, flag, and every attribute.
    for (label, generic_payload) in every_row_variant() {
        for start in every_start() {
            let generic_entry = start.map(|(status, flag)| existing(status, flag));
            let expected = apply_report(generic_entry.as_ref(), &generic_payload, NOW);

            for (target, pid) in TABLE_TARGETS {
                let mut payload = generic_payload.clone();
                payload.target = Some(target.into());
                payload.pid = pid;
                let entry = start.map(|(status, flag)| {
                    let mut e = existing(status, flag);
                    e.target = target.into();
                    e
                });
                let outcome = apply_report(entry.as_ref(), &payload, NOW);
                match &outcome {
                    Outcome::Ignored => {}
                    Outcome::Removed { previous } => assert_eq!(previous.target, target),
                    Outcome::Updated { entry, .. } => assert_eq!(entry.target, target),
                }
                assert_eq!(
                    with_generic_target(outcome),
                    expected,
                    "{label} / target={target} / start={start:?}"
                );
            }
        }
    }
}

#[test]
fn seen_is_independent_of_the_target_kind() {
    // §3.4 seen row: the same for every target kind, including a session in
    // a terminal shiibar can't drive.
    for (target, _) in TABLE_TARGETS {
        for status in [Status::Working, Status::Waiting, Status::Idle] {
            for flag in [false, true] {
                let generic = existing(status, flag);
                let mut entry = generic.clone();
                entry.target = target.into();
                assert_eq!(
                    with_generic_target(apply_seen(Some(&entry), NOW)),
                    apply_seen(Some(&generic), NOW),
                    "seen / target={target} / start={status:?}(flag={flag})"
                );
            }
        }
    }
}
