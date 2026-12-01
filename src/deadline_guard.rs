//! Guard: no new fixed-deadline verdict in a test (the owner's rule: a clock
//! may bound a wait, never conclude a fact).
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
//! What it can't see, being a text count, needs reading:
//!
//! - a sleep then an assertion (`sleep(500ms); assert!(happened())`), which
//!   reads no clock; sleeps aren't counted, since a poll loop sleeps between
//!   looks;
//! - the clock read under another name (`use std::time::Instant as Clock;
//!   Clock::now()`, `SystemTime::now()`) or taken as a function value (`let
//!   clock = Instant::now; clock()`);
//! - Instants compared in a function they were passed to (`fn late(now:
//!   Instant, until: Instant) -> bool { now > until }`);
//! - a `recv_timeout` or a socket's read timeout read as "nothing came";
//! - a reading moved into a helper of production code the test calls;
//! - test code in a file that is neither named as a test module
//!   (`size_guard::is_test_module`) nor inside a `#[cfg(test)] mod`
//!   (`guard_support::production_half`).

use crate::size_guard::{is_test_module, rust_sources};
use std::path::Path;

/// What is counted: each reading of the clock.
const SHAPES: &[&str] = &["Instant::now()", ".elapsed()"];

/// Files left out: the hang guard itself, and the guards that name the
/// shapes (this one and `jar_process`'s `fixed_waits`).
const EXEMPT: &[&str] = &[
    "src/patience.rs",
    "src/deadline_guard.rs",
    "tests/jar_process/fixed_waits.rs",
];

/// Each file with clock readings in its tests when the guard landed,
/// sorted, at its count then. An entry only moves down, then out.
const PINS: &[(&str, usize)] = &[
    ("crates/spyc-jar/src/client.rs", 2),
    ("crates/spyc-jar/src/jar/mod.rs", 3),
    ("src/agent/claude_metrics/follow_tests.rs", 2),
    ("src/agent/waiting.rs", 7),
    ("src/app/activity.rs", 2),
    ("src/app/agent_hud/tests.rs", 24),
    ("src/app/agent_status.rs", 10),
    ("src/app/attention.rs", 3),
    ("src/app/clipboard.rs", 12),
    ("src/app/codex_pin.rs", 4),
    ("src/app/cooking.rs", 2),
    ("src/app/harness_tests/agent_approval.rs", 7),
    ("src/app/harness_tests/agent_hint.rs", 2),
    ("src/app/harness_tests/agent_readiness.rs", 6),
    ("src/app/harness_tests/agent_waiting.rs", 30),
    ("src/app/harness_tests/agy_live.rs", 12),
    ("src/app/harness_tests/archive/pending.rs", 6),
    ("src/app/harness_tests/away_recap.rs", 2),
    ("src/app/harness_tests/blocked_label.rs", 2),
    ("src/app/harness_tests/branch_diff.rs", 1),
    ("src/app/harness_tests/claude_home.rs", 4),
    ("src/app/harness_tests/clicks.rs", 3),
    ("src/app/harness_tests/codex_output.rs", 10),
    ("src/app/harness_tests/codex_questions.rs", 16),
    ("src/app/harness_tests/ctrl_w.rs", 5),
    ("src/app/harness_tests/disk_tree.rs", 2),
    ("src/app/harness_tests/esc_guard.rs", 1),
    ("src/app/harness_tests/handover.rs", 2),
    ("src/app/harness_tests/jar_captures.rs", 2),
    ("src/app/harness_tests/jar_signals.rs", 6),
    ("src/app/harness_tests/jar_start.rs", 3),
    ("src/app/harness_tests/jump_default.rs", 2),
    ("src/app/harness_tests/kitty_keys.rs", 1),
    ("src/app/harness_tests/list_double_click.rs", 2),
    ("src/app/harness_tests/mcp.rs", 2),
    ("src/app/harness_tests/mod.rs", 3),
    ("src/app/harness_tests/never_twice.rs", 4),
    ("src/app/harness_tests/pane.rs", 10),
    ("src/app/harness_tests/process_cwd.rs", 2),
    ("src/app/harness_tests/program_status.rs", 3),
    ("src/app/harness_tests/project_config.rs", 1),
    ("src/app/harness_tests/project_landings.rs", 12),
    ("src/app/harness_tests/project_move.rs", 2),
    ("src/app/harness_tests/project_switch.rs", 3),
    ("src/app/harness_tests/project_tabs.rs", 34),
    ("src/app/harness_tests/projects_attention.rs", 5),
    ("src/app/harness_tests/projects_close.rs", 3),
    ("src/app/harness_tests/projects_mcp.rs", 1),
    ("src/app/harness_tests/projects_open.rs", 4),
    ("src/app/harness_tests/projects_plumbing.rs", 2),
    ("src/app/harness_tests/prompt_templates.rs", 4),
    ("src/app/harness_tests/send_selection.rs", 2),
    ("src/app/harness_tests/session_restore.rs", 1),
    ("src/app/harness_tests/setenv.rs", 2),
    ("src/app/harness_tests/shell_agents.rs", 6),
    ("src/app/harness_tests/startup_commands.rs", 4),
    ("src/app/harness_tests/tab_cwd.rs", 2),
    ("src/app/harness_tests/transcript_mermaid.rs", 2),
    ("src/app/jar_upgrades.rs", 4),
    ("src/app/jarless.rs", 2),
    ("src/app/loop_steps.rs", 7),
    ("src/app/lua.rs", 9),
    ("src/app/lua_events.rs", 2),
    ("src/app/mod_tests.rs", 12),
    ("src/app/mouse/hint_tests.rs", 1),
    ("src/app/mouse/make_menu_tests.rs", 2),
    ("src/app/mouse/menu_tests.rs", 2),
    ("src/app/mouse/mod.rs", 9),
    ("src/app/mouse/pager_menu_tests.rs", 2),
    ("src/app/mouse/pane_copy_tests.rs", 4),
    ("src/app/mouse/route.rs", 8),
    ("src/app/mouse/scroll.rs", 4),
    ("src/app/mouse/selection.rs", 9),
    ("src/app/pane_input.rs", 10),
    ("src/app/pane_scroll.rs", 2),
    ("src/app/pre_recv.rs", 1),
    ("src/app/proc.rs", 2),
    ("src/app/session.rs", 4),
    ("src/app/shell_agents.rs", 2),
    ("src/app/sources.rs", 4),
    ("src/app/state/tests/mod.rs", 1),
    ("src/app/stderr_log.rs", 2),
    ("src/app/streaming.rs", 6),
    ("src/clipboard.rs", 5),
    ("src/mcp/tests/slow_replies.rs", 2),
    ("src/pane/engine_ghostty/jar_snapshot.rs", 2),
    ("src/pane/jar/repaint.rs", 2),
    ("src/pane/jar/take.rs", 1),
    ("src/pane/jar/test_dir.rs", 2),
    ("src/pane/jar/tests.rs", 36),
    ("src/pane/pty_host.rs", 2),
    ("src/pane/pty_host/input_writer.rs", 2),
    ("src/pane/tabs.rs", 2),
    ("src/pane/tests.rs", 2),
    ("src/proc_group.rs", 2),
    ("src/terminal/image_probe.rs", 2),
    ("src/terminal_probe_tests.rs", 2),
    ("tests/continued.rs", 6),
    ("tests/jar_adopt.rs", 12),
    ("tests/jar_attach.rs", 35),
    ("tests/jar_compat.rs", 8),
    ("tests/jar_differ.rs", 6),
    ("tests/jar_process.rs", 26),
    ("tests/jar_process/contain.rs", 3),
    ("tests/jar_process/ownership.rs", 5),
    ("tests/jar_process/sequences.rs", 6),
    ("tests/jar_process/timers.rs", 10),
    ("tests/jar_process/upgrade.rs", 15),
    ("tests/mcp_proxy.rs", 4),
    ("tests/pane_roundtrip.rs", 2),
    ("tests/session_jar.rs", 10),
    ("tests/status_hook_reporter.rs", 6),
    ("tests/statusline_wrapper.rs", 4),
];

/// The clock readings in `text`.
fn count(text: &str) -> usize {
    SHAPES.iter().map(|s| text.matches(s).count()).sum()
}

/// The clock readings in `src`'s test code: all of a test module's,
/// and otherwise those `production_half` drops.
fn in_tests(path: &str, src: &str) -> usize {
    if is_test_module(path) {
        count(src)
    } else {
        count(src).saturating_sub(count(&crate::guard_support::production_half(src)))
    }
}

/// What's wrong with a file's count against its pin, if anything.
fn verdict(path: &str, found: usize, pin: Option<usize>) -> Option<String> {
    match pin {
        None if found > 0 => Some(format!(
            "{path}: {found} clock reading(s) in its tests, and no pin: wait through \
             crate::patience (a hang guard, not a verdict) or on an event"
        )),
        Some(p) if found > p => Some(format!(
            "{path}: {found} clock readings in its tests, over its pin {p}: wait through \
             crate::patience or on an event; never raise a pin"
        )),
        Some(p) if found < p => Some(format!(
            "{path}: {found} clock readings in its tests, under its pin {p}: lower the pin \
             in deadline_guard::PINS{}",
            if found == 0 {
                " (delete the entry)"
            } else {
                ""
            }
        )),
        _ => None,
    }
}

#[test]
fn no_test_gains_a_fixed_deadline_verdict() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    let test_files = sources.iter().filter(|(p, _)| is_test_module(p)).count();
    assert!(
        sources.len() > 300 && test_files > 50,
        "read {} files, {test_files} of them test modules: the guard would check nothing",
        sources.len()
    );
    let mut found: Vec<(String, usize)> = sources
        .iter()
        .filter(|(p, _)| !EXEMPT.contains(&p.as_str()))
        .map(|(p, src)| (p.clone(), in_tests(p, src)))
        .collect();
    found.sort();
    let pin = |p: &str| PINS.iter().find(|(f, _)| *f == p).map(|(_, n)| *n);
    let mut wrong: Vec<String> = found
        .iter()
        .filter_map(|(p, n)| verdict(p, *n, pin(p)))
        .collect();
    for (p, _) in PINS {
        if !found.iter().any(|(f, _)| f == p) {
            wrong.push(format!("{p}: pinned, and gone: delete its entry"));
        }
    }
    let now: Vec<String> = found
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(p, n)| format!("    (\"{p}\", {n}),"))
        .collect();
    assert!(
        wrong.is_empty(),
        "{}\n\nthe counts now:\n{}",
        wrong.join("\n"),
        now.join("\n")
    );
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
               #[cfg(test)]\nmod tests {\n    fn g() { assert!(Instant::now() < end); }\n}\n";
    assert_eq!(
        in_tests("src/a.rs", src),
        1,
        "the production reading isn't counted"
    );
    assert_eq!(
        in_tests("src/a_tests.rs", src),
        2,
        "a test module counts whole"
    );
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
    let names: Vec<&str> = PINS.iter().map(|(f, _)| *f).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(names, sorted, "PINS sorted, one entry per file");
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
