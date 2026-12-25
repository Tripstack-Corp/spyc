//! Guard: no new fixed-deadline verdict in a test (a clock may bound a wait,
//! never conclude a fact).
//!
//! A test that waits for a state polls it through `crate::patience`, which
//! fails only at a hang guard, or waits on an event. What this counts, in test
//! code only, is every reading of the clock: `Instant::now()` and
//! `.elapsed()`. Most deadline verdicts read it in the test itself:
//! `assert!(Instant::now() < until)`, `let now = Instant::now(); assert!(now <
//! until)`, `start.elapsed().as_secs() < 5`,
//! `end.saturating_duration_since(Instant::now())`. Not every reading is a
//! verdict (an event's time handed to the code under test, a bound the code
//! promises, such as an upgrade's `UPGRADE_AT_MOST`), so the count is a
//! ratchet, not a ban, as `size_guard` is: each file that held some when the
//! guard landed is pinned at its count, and from there the count only falls.
//! A file without a pin that gains one fails; a pinned file that gains one
//! fails; a pinned file that has fewer fails until its pin follows it down,
//! and one with none left until its pin is deleted.
//!
//! A file's readings can stay level while one of them becomes a verdict, so a
//! second ratchet counts the verdicts themselves, the shape #1839 had: an
//! assert, a failing `if` or a loop that runs out, concluding from the clock or
//! a deadline made from it, and a `recv_timeout` read as "it came". [`verdicts`]
//! says which shapes count. Its pins, [`VERDICT_PINS`], move the same way.
//!
//! Test code is a file named as a test module (`size_guard::is_test_module`),
//! a file declared under a test cfg (`#[cfg(test)] mod name;`) or opening
//! with `#![cfg(test)]`, and every module such a file declares
//! (`guard_support::test_module_files`); and in any other file, each item
//! under a test cfg, `#[cfg(all(test, …))]` included, and each `#[test]`
//! function (`guard_support::test_spans`).
//!
//! What it can't see, being a text count, needs reading. Test code it doesn't
//! know as test code:
//!
//! - a test cfg written another way (`#[cfg(not(not(test)))]`) or over more
//!   than one line;
//! - a module declared inside an inline test module.
//!
//! Waits it doesn't take for verdicts:
//!
//! - a sleep then an assertion (`sleep(500ms); assert!(happened())`), which
//!   reads no clock; sleeps aren't counted, since a poll loop sleeps between
//!   looks; a poll loop that counts its tries, then asserts;
//! - the clock read under another name (`use std::time::Instant as Clock;
//!   Clock::now()`, `SystemTime::now()`) or taken as a function value (`let
//!   clock = Instant::now; clock()`);
//! - a helper that hides the clock and returns a bool
//!   (`assert!(arrived_within(rx, WAIT))`), and Instants compared in a
//!   function they were passed to (`fn late(now: Instant, until: Instant) ->
//!   bool { now > until }`);
//! - a nested function's or a closure's `Instant` parameters, and a function
//!   after a struct with a `fn(…)` field, whose parameters are lost;
//! - an `assert_eq!` on a clock value with no `<` or `>` in it
//!   (`assert_eq!(start.elapsed().as_secs(), 0)`, `assert_eq!(late, false)`);
//! - a `match` guard on the clock (`Err(_) if Instant::now() > d => panic!`),
//!   an `if` on the clock whose block ends in `Err(…)` as its value, and a
//!   `let … else` on a deadline (`let Some(until) = t.checked_add(W) else`);
//! - other ways of reading a `recv_timeout` as "it came"
//!   (`.context(…)?`, `.map(…).is_ok()`), a condvar's `wait_timeout` read
//!   as "not timed out", and a socket's read timeout;
//! - a `recv_timeout` or a socket's read timeout read as "nothing came";
//! - a `recv_timeout` whose timeout breaks out of a loop that an assert
//!   follows (`Err(_) => break`, then `assert!(…)`), and a deadline loop
//!   whose verdict comes after the block around it;
//! - a reading moved into a helper of production code the test calls, or
//!   inside a `macro_rules!` body.
//!
//! And it counts some that aren't verdicts: an `if` on the clock that panics
//! on a precondition (`if now < start { panic!(…) }`); an assert on a `let`
//! bound to a struct literal that holds a clock; a stored instant compared
//! for equality; `assert!(!matches!(rx.recv_timeout(W), Ok(_)))`, which
//! asserts nothing came; a shadowed name; a lower bound
//! (`elapsed() >= DEBOUNCE`), which load only makes longer; a turbofish
//! read as a comparison in an `assert_eq!`; any name holding `assert` after
//! a deadline loop (`let reasserted`); a `match` whose `Timeout` arm waits
//! on through `patience` while its `Disconnected` arm panics; and a
//! `recv_timeout(HANG_GUARD)` that is itself a hang guard. They are pinned
//! with the rest.

mod verdicts;

use crate::guard_support::{test_module_files, test_spans};
use crate::size_guard::{is_test_module, rust_sources};
use std::path::Path;
use verdicts::verdicts;

/// What is counted: each reading of the clock.
const SHAPES: &[&str] = &["Instant::now()", ".elapsed()"];

/// Files left out: the hang guard itself, and the guards that name the
/// shapes (this one and `jar_process`'s `fixed_waits`).
const EXEMPT: &[&str] = &[
    "crates/spyc-jar/src/patience.rs",
    "src/deadline_guard.rs",
    "src/deadline_guard/verdicts.rs",
    "tests/jar_process/fixed_waits.rs",
];

/// Each file with clock readings in its tests when the guard landed,
/// sorted, at its count then. An entry only moves down, then out.
const PINS: &[(&str, usize)] = &[
    ("crates/spyc-jar/src/client.rs", 2),
    ("crates/spyc-jar/src/jar/mod.rs", 3),
    ("src/agent/waiting.rs", 7),
    ("src/app/activity.rs", 2),
    ("src/app/agent_hud/tests.rs", 14),
    ("src/app/agent_status.rs", 10),
    ("src/app/attention.rs", 3),
    ("src/app/clipboard.rs", 12),
    ("src/app/codex_pin.rs", 4),
    ("src/app/cooking.rs", 2),
    ("src/app/git_view_session.rs", 1),
    ("src/app/harness_tests/agent_approval.rs", 5),
    ("src/app/harness_tests/agent_readiness.rs", 4),
    ("src/app/harness_tests/agent_waiting.rs", 30),
    ("src/app/harness_tests/agy_live.rs", 12),
    ("src/app/harness_tests/blocked_label.rs", 2),
    ("src/app/harness_tests/branch_diff.rs", 1),
    ("src/app/harness_tests/clicks.rs", 3),
    ("src/app/harness_tests/codex_questions.rs", 14),
    ("src/app/harness_tests/ctrl_w.rs", 1),
    ("src/app/harness_tests/esc_guard.rs", 1),
    ("src/app/harness_tests/jar_start.rs", 3),
    ("src/app/harness_tests/kitty_keys.rs", 1),
    ("src/app/harness_tests/list_double_click.rs", 2),
    ("src/app/harness_tests/mcp.rs", 2),
    ("src/app/harness_tests/mod.rs", 3),
    ("src/app/harness_tests/pane.rs", 2),
    ("src/app/harness_tests/program_status.rs", 1),
    ("src/app/harness_tests/project_config.rs", 1),
    ("src/app/harness_tests/project_move.rs", 2),
    ("src/app/harness_tests/project_switch.rs", 1),
    ("src/app/harness_tests/project_tabs.rs", 28),
    ("src/app/harness_tests/projects_attention.rs", 5),
    ("src/app/harness_tests/projects_close.rs", 1),
    ("src/app/harness_tests/projects_mcp.rs", 1),
    ("src/app/harness_tests/session_restore.rs", 1),
    ("src/app/harness_tests/shell_agents.rs", 2),
    ("src/app/jar_upgrades.rs", 4),
    ("src/app/jarless.rs", 2),
    ("src/app/loop_steps.rs", 7),
    ("src/app/lua.rs", 9),
    ("src/app/lua_events.rs", 2),
    ("src/app/mod_tests.rs", 12),
    ("src/app/mouse/hint_tests.rs", 1),
    ("src/app/mouse/menu_tests.rs", 2),
    ("src/app/mouse/mod.rs", 9),
    ("src/app/mouse/pane_copy_tests.rs", 2),
    ("src/app/mouse/route.rs", 8),
    ("src/app/mouse/scroll.rs", 4),
    ("src/app/mouse/selection.rs", 9),
    ("src/app/pane_input.rs", 10),
    ("src/app/pane_scroll.rs", 2),
    ("src/app/pre_recv.rs", 1),
    ("src/app/proc.rs", 2),
    ("src/app/run.rs", 3),
    ("src/app/session.rs", 1),
    ("src/app/shell_agents.rs", 2),
    ("src/app/sources.rs", 4),
    ("src/app/state/tests/mod.rs", 1),
    ("src/app/stderr_log.rs", 2),
    ("src/app/streaming.rs", 2),
    ("src/app/test_harness.rs", 4),
    ("src/clipboard.rs", 5),
    ("src/mcp/tests/slow_replies.rs", 2),
    ("src/pane/engine_ghostty/jar_snapshot.rs", 2),
    ("src/pane/jar/fake.rs", 2),
    ("src/pane/jar/owner_tests.rs", 2),
    ("src/pane/jar/repaint.rs", 1),
    ("src/pane/jar/take.rs", 1),
    ("src/pane/jar/test_dir.rs", 2),
    ("src/pane/jar/tests.rs", 7),
    ("src/pane/pty_host.rs", 2),
    ("src/pane/pty_host/input_writer.rs", 2),
    ("src/pane/tabs.rs", 2),
    ("src/pane/tests.rs", 2),
    ("src/proc_group.rs", 2),
    ("src/terminal/image_probe.rs", 2),
    // The relay's delay: when each read came, and how long it has been held.
    ("tests/common/relay.rs", 2),
    ("tests/jar_adopt.rs", 8),
    ("tests/jar_compat.rs", 2),
    ("tests/jar_differ.rs", 4),
    ("tests/jar_process.rs", 26),
    ("tests/jar_process/contain.rs", 3),
    ("tests/jar_process/ownership.rs", 5),
    ("tests/jar_process/sequences.rs", 6),
    ("tests/jar_process/timers.rs", 8),
    ("tests/jar_process/upgrade.rs", 11),
    ("tests/jar_remote.rs", 2),
    ("tests/mcp_proxy.rs", 2),
    ("tests/pane_roundtrip.rs", 2),
    ("tests/status_hook_reporter.rs", 6),
];

/// The clock readings in `text`.
fn count(text: &str) -> usize {
    SHAPES.iter().map(|s| text.matches(s).count()).sum()
}

/// Each file with clock verdicts in its tests when the verdict count landed,
/// sorted, at its count then. An entry only moves down, then out.
const VERDICT_PINS: &[(&str, usize)] = &[
    ("crates/spyc-jar/src/client.rs", 2),
    ("src/agent/claude_metrics/account.rs", 1),
    ("src/agent/claude_metrics/follow_tests.rs", 2),
    ("src/agent/codex_metrics/watch/tests.rs", 9),
    ("src/app/agent_hud/tests.rs", 6),
    ("src/app/clipboard.rs", 6),
    ("src/app/harness_tests/agent_approval.rs", 1),
    ("src/app/harness_tests/jar_signals.rs", 1),
    ("src/app/harness_tests/jar_start.rs", 1),
    ("src/app/harness_tests/mcp.rs", 1),
    ("src/app/harness_tests/mod.rs", 1),
    ("src/app/harness_tests/never_twice.rs", 1),
    ("src/app/harness_tests/pane.rs", 1),
    ("src/app/harness_tests/startup_commands.rs", 1),
    ("src/app/jarless.rs", 1),
    ("src/app/landing.rs", 1),
    ("src/app/lua_events.rs", 3),
    ("src/app/mouse/mod.rs", 3),
    ("src/app/mouse/scroll.rs", 2),
    ("src/app/mouse/tab_hit.rs", 1),
    ("src/app/pane_input.rs", 5),
    ("src/app/proc.rs", 1),
    ("src/app/stderr_log.rs", 1),
    ("src/app/test_harness.rs", 1),
    ("src/clipboard.rs", 3),
    ("src/fs/finder.rs", 1),
    ("src/fs/grep.rs", 1),
    ("src/lua/worker.rs", 10),
    ("src/mcp/statusline.rs", 1),
    ("src/mcp/tests/attribution.rs", 2),
    ("src/mcp/tests/control.rs", 1),
    ("src/mcp/tests/mod.rs", 1),
    ("src/mcp/tests/slow_replies.rs", 1),
    ("src/mcp/tests/status_events.rs", 4),
    ("src/pane/jar/exit_ack_tests.rs", 1),
    ("src/pane/jar/fake.rs", 2),
    ("src/pane/jar/owner_tests.rs", 1),
    ("src/pane/jar/record_tests.rs", 2),
    ("src/pane/jar/slow_start_tests.rs", 4),
    ("src/pane/jar/test_dir.rs", 1),
    ("src/pane/jar/tests.rs", 8),
    ("src/pane/pty_host.rs", 1),
    ("src/pane/pty_host/input_writer.rs", 17),
    ("src/pane/tests.rs", 2),
    ("src/proc_group.rs", 1),
    ("src/state/event_log.rs", 3),
    ("src/taskfile/tests.rs", 1),
    ("src/terminal/image_probe.rs", 1),
    ("tests/jar_attach.rs", 1),
    ("tests/jar_compat.rs", 1),
    ("tests/jar_differ.rs", 2),
    ("tests/jar_process.rs", 8),
    ("tests/jar_process/contain.rs", 1),
    ("tests/jar_process/ownership.rs", 1),
    ("tests/jar_process/pause_points.rs", 1),
    ("tests/jar_process/sequences.rs", 2),
    ("tests/jar_process/upgrade.rs", 4),
    // A lower bound: a key's echo takes the relay's delay at the least.
    ("tests/jar_remote.rs", 1),
    ("tests/pane_roundtrip.rs", 1),
    ("tests/status_hook_reporter.rs", 3),
];

/// `src`'s test code: all of it for a test file, and otherwise its test-only
/// items.
fn test_code(src: &str, test_file: bool) -> String {
    if test_file {
        return src.to_string();
    }
    let lines: Vec<&str> = src.split('\n').collect();
    test_spans(src)
        .into_iter()
        .map(|span| lines[span].join("\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What's wrong with a file's count against its pin in `table`, if anything.
fn against_pin(
    what: &str,
    table: &str,
    path: &str,
    found: usize,
    pin: Option<usize>,
) -> Option<String> {
    match pin {
        None if found > 0 => Some(format!(
            "{path}: {found} {what} in its tests, and no pin: wait through \
             crate::patience (a hang guard, not a verdict) or on an event"
        )),
        Some(p) if found > p => Some(format!(
            "{path}: {found} {what} in its tests, over its pin {p}: wait through \
             crate::patience or on an event; never raise a pin"
        )),
        Some(p) if found < p => Some(format!(
            "{path}: {found} {what} in its tests, under its pin {p}: lower the pin \
             in deadline_guard::{table}{}",
            if found == 0 {
                " (delete the entry)"
            } else {
                ""
            }
        )),
        _ => None,
    }
}

/// What's wrong with a file's clock readings against its pin, if anything.
fn verdict(path: &str, found: usize, pin: Option<usize>) -> Option<String> {
    against_pin("clock reading(s)", "PINS", path, found, pin)
}

/// Every file's `measure` of its tests against `pins`: an error naming each
/// file that is wrong and listing the counts now, or nothing.
fn ratchet(
    what: &str,
    table: &str,
    pins: &[(&str, usize)],
    measure: fn(&str) -> usize,
) -> Option<String> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    let declared = test_module_files(&sources, is_test_module);
    let test_file = |p: &str| is_test_module(p) || declared.contains(p);
    let test_files = sources.iter().filter(|(p, _)| test_file(p)).count();
    assert!(
        sources.len() > 300 && test_files > 50 && declared.len() > 20,
        "read {} files, {test_files} of them test files, {} declared under a test cfg: \
         the guard would check nothing",
        sources.len(),
        declared.len()
    );
    let mut found: Vec<(String, usize)> = sources
        .iter()
        .filter(|(p, _)| !EXEMPT.contains(&p.as_str()))
        .map(|(p, src)| (p.clone(), measure(&test_code(src, test_file(p)))))
        .collect();
    found.sort();
    let pin = |p: &str| pins.iter().find(|(f, _)| *f == p).map(|(_, n)| *n);
    let mut wrong: Vec<String> = found
        .iter()
        .filter_map(|(p, n)| against_pin(what, table, p, *n, pin(p)))
        .collect();
    for (p, _) in pins {
        if !found.iter().any(|(f, _)| f == p) {
            wrong.push(format!("{p}: pinned, and gone: delete its entry"));
        }
    }
    let now: Vec<String> = found
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(p, n)| format!("    (\"{p}\", {n}),"))
        .collect();
    (!wrong.is_empty()).then(|| {
        format!(
            "{}\n\nthe counts now:\n{}",
            wrong.join("\n"),
            now.join("\n")
        )
    })
}

#[test]
fn no_test_gains_a_fixed_deadline_verdict() {
    if let Some(wrong) = ratchet("clock reading(s)", "PINS", PINS, count) {
        panic!("{wrong}");
    }
}

#[test]
fn no_test_concludes_from_a_deadline() {
    if let Some(wrong) = ratchet("clock verdict(s)", "VERDICT_PINS", VERDICT_PINS, verdicts) {
        panic!("{wrong}");
    }
}

#[test]
fn the_ratchet_turns_one_way() {
    assert_eq!(verdict("a.rs", 0, None), None);
    assert!(verdict("a.rs", 1, None).is_some_and(|w| w.contains("no pin")));
    assert!(verdict("a.rs", 3, Some(2)).is_some_and(|w| w.contains("over its pin")));
    assert_eq!(verdict("a.rs", 2, Some(2)), None);
    assert!(verdict("a.rs", 1, Some(2)).is_some_and(|w| w.contains("lower the pin")));
    assert!(verdict("a.rs", 0, Some(2)).is_some_and(|w| w.contains("delete the entry")));
}

#[test]
fn only_test_code_is_counted() {
    let src = "fn f() { if Instant::now() < end {} }\n\
               #[cfg(test)]\nmod tests {\n    fn g() { assert!(Instant::now() < end); }\n}\n\
               #[cfg(all(test, target_os = \"linux\"))]\nmod linux {\n    fn h() { Instant::now(); }\n}\n\
               #[cfg(any(test, target_os = \"linux\"))]\nfn both() { Instant::now(); }\n\
               #[cfg(test)]\nfn helper() -> Instant {\n    Instant::now()\n}\n";
    assert_eq!(
        count(&test_code(src, false)),
        3,
        "the test-only items' readings, and not production's or an any(test, …)'s"
    );
    assert_eq!(count(&test_code(src, true)), 5, "a test file counts whole");
}

#[test]
fn a_deadline_verdict_that_reads_the_clock_is_counted() {
    for verdict in [
        "assert!(Instant::now() < until, \"never\");",
        "let now = Instant::now(); assert!(now < until, \"never\");",
        "assert!(start.elapsed().as_secs() < 5, \"never\");",
        "let left = end.saturating_duration_since(std::time::Instant::now());",
        "if t.elapsed() >= d { panic!(\"never\") }",
    ] {
        assert_eq!(count(verdict), 1, "{verdict}");
    }
}

#[test]
fn pins_are_sorted_with_one_entry_per_file() {
    for (table, pins) in [("PINS", PINS), ("VERDICT_PINS", VERDICT_PINS)] {
        let names: Vec<&str> = pins.iter().map(|(f, _)| *f).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(names, sorted, "{table} sorted, one entry per file");
    }
}

#[test]
fn a_wait_through_patience_says_it_hung_and_not_why() {
    let mut patience = crate::patience::Patience::guarded("a state", std::time::Duration::ZERO);
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        patience.tick(|| "seen nothing".to_string());
    }));
    let message = ended
        .expect_err("past its guard, the wait ends")
        .downcast::<String>()
        .map_or_else(|_| String::new(), |s| *s);
    assert!(
        message.starts_with("hang guard, not a verdict: still waiting for a state")
            && message.ends_with("seen nothing"),
        "{message}"
    );
}
