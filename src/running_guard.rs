//! Guard: one place decides whether a process runs (#1968),
//! `crate::running`. `kill(pid, 0)` finds a zombie, which has ended, so a
//! `test_kill_process(` anywhere else, in spyc, its tests or the jar crate,
//! is a second judge that counts one as running. A group's
//! (`test_kill_process_group(`) is asked for only in the files listed. It reads
//! code, not comments or strings.
//!
//! A spyc has ended once its first thread has, and a program hasn't while
//! another thread of it runs, so a judge of a pid must know which it has: the
//! second guard lists every file that names a judge, and whose pid it asks of.
//! A file that asks through a function of another file's isn't listed: the
//! file that function is in is.

use crate::guard_support::{code_only, production_half, test_module_files};
use crate::size_guard::{is_test_module, rust_sources};
use std::path::Path;

/// The one file that asks.
const ONE_PLACE: &str = "src/running.rs";

/// The files that ask it of a group, whose processes one signal finds though
/// all of them have ended, until they are reaped.
const OF_A_GROUP: [&str; 3] = [
    // Who holds the kitty flags, or has a paste: one counted as running until
    // it is reaped keeps them that long.
    "src/pane/kitty.rs",
    // A look that listed none of the group: found, it is looked for again.
    "src/proc_group/looks.rs",
    // Waits for a killed group to go, and reads its members beside it.
    "src/proc_group/zombie_tests.rs",
];

/// The lines of `src` that ask the kernel for a process.
fn asks(src: &str) -> Vec<usize> {
    lines_with(src, "test_kill_process(")
}

/// The lines of `src` whose code holds `call`.
fn lines_with(src: &str, call: &str) -> Vec<usize> {
    code_only(src)
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains(call))
        .map(|(n, _)| n + 1)
        .collect()
}

#[test]
fn one_place_says_whether_a_process_runs() {
    let sources = rust_sources(Path::new(env!("CARGO_MANIFEST_DIR")));
    let elsewhere: Vec<String> = sources
        .iter()
        .filter(|(path, _)| path != ONE_PLACE)
        .flat_map(|(path, src)| asks(src).into_iter().map(move |n| format!("{path}:{n}")))
        .collect();
    assert!(
        elsewhere.is_empty(),
        "these ask `kill(pid, 0)` themselves, which counts a zombie as running: \
         ask `crate::running::runs` or `signalable`:\n{}",
        elsewhere.join("\n")
    );
    // A walk that finds nothing passes everything.
    for root in ["src/", "tests/", "crates/spyc-jar/src/"] {
        assert!(
            sources.iter().any(|(path, _)| path.starts_with(root)),
            "the walk read nothing under {root}"
        );
    }
    let one = sources.iter().find(|(path, _)| path == ONE_PLACE);
    assert!(
        one.is_some_and(|(_, src)| !asks(src).is_empty()),
        "{ONE_PLACE} doesn't ask, so the guard looks for the wrong call"
    );
}

/// #2662: a group is asked for only in the files listed, each saying what a
/// group that has ended and isn't reaped costs it.
#[test]
fn a_group_is_asked_for_only_where_an_ended_one_may_answer() {
    let sources = rust_sources(Path::new(env!("CARGO_MANIFEST_DIR")));
    let mut asking: Vec<&str> = (sources.iter())
        .filter(|(_, src)| !lines_with(src, "test_kill_process_group(").is_empty())
        .map(|(path, _)| path.as_str())
        .collect();
    asking.sort_unstable();
    assert_eq!(
        asking, OF_A_GROUP,
        "a signal 0 finds a group nobody has reaped: list the file in `OF_A_GROUP` with what \
         that costs it, or read the group's members"
    );
}

/// Whose pid a file judges.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// A spyc's: judged by its first thread (`saved_spyc`, `start_of_spyc`).
    Spyc,
    /// A spyc's, judged as a program is: one that can't end yet reads as
    /// running, which costs only what the entry says.
    SpycAsAnyProgram,
    /// A jar's or a program's, or a start read to be saved.
    Other,
}

/// Every production file that names one of the judges below, but where they
/// are ([`HOMES`]). One given a spyc's pid asks `saved_spyc` or
/// `start_of_spyc` (SPYC-TRAP `spyc-ends-with-its-first-thread`), unless
/// nothing of its session hangs on the answer.
const JUDGES: &[(&str, Whose)] = &[
    // A run's staging directory, left for a later sweep.
    ("src/app/archive.rs", Whose::SpycAsAnyProgram),
    // A restored tab's jar, by its lock's holder.
    ("src/app/pane_starts/held.rs", Whose::Other),
    // What a tab's program left running.
    ("src/app/pane_starts/unseen.rs", Whose::Other),
    // An agent in a shell tab.
    ("src/app/shell_agents.rs", Whose::Other),
    // A spyc's context file, left for a later sweep.
    ("src/context.rs", Whose::SpycAsAnyProgram),
    // The spyc that asked for a status trace: its reports are traced on.
    ("src/mcp/mod.rs", Whose::SpycAsAnyProgram),
    // A spyc's MCP socket and root file, left for a later sweep.
    ("src/mcp/server.rs", Whose::SpycAsAnyProgram),
    // What a tab's program left running.
    ("src/pane/earlier.rs", Whose::Other),
    // What was in front in a tab as lines were pasted there.
    ("src/pane/held_paste.rs", Whose::Other),
    // The session's spyc; `identity` names a process by its start.
    ("src/pane/jar/attach.rs", Whose::Spyc),
    // A tab's jar.
    ("src/pane/jar/confirmed.rs", Whose::Other),
    // What a tab's program left running.
    ("src/pane/jar/exit_watch.rs", Whose::Other),
    // A tab's jar.
    ("src/pane/jar/mod.rs", Whose::Other),
    // A tab's program, ended by a quit's signal.
    ("src/pane/jar/quit_ended.rs", Whose::Other),
    // A session's jar, by its lock's holder, or as this spyc started it.
    ("src/pane/jar/session.rs", Whose::Other),
    // The spyc a session's jar runs.
    ("src/pane/jar/session/named.rs", Whose::Spyc),
    // The session's spyc, which `spyc shutdown` asked to end.
    ("src/pane/jar/shutdown.rs", Whose::Spyc),
    // The program a failed start's jar ran.
    ("src/pane/jar/start_mark.rs", Whose::Other),
    // A jar's owner.
    ("src/pane/jar/take.rs", Whose::Spyc),
    // A tab's program, whose environment is read.
    ("src/pane/launch_env.rs", Whose::Other),
    // The maker of an SSH-agent link's temporary name, left for a later sweep.
    ("src/pane/ssh_agent.rs", Whose::SpycAsAnyProgram),
    // The spyc whose ssh connections are left.
    ("src/remote/control.rs", Whose::Spyc),
    // The spyc that saved a session.
    ("src/state/sessions/manifest.rs", Whose::Spyc),
    // A run's log, left for a later sweep.
    ("src/stderr_capture.rs", Whose::SpycAsAnyProgram),
];

/// Where the judges are, each made of the others.
const HOMES: [&str; 3] = ["src/proc_group", "src/running.rs", "src/sysinfo.rs"];

const OF_A_SPYC: [&str; 3] = [
    "proc_group::saved_spyc",
    "proc_group::start_of_spyc",
    "running::spyc_has_ended",
];
const OF_ANY: [&str; 14] = [
    "proc_group::saved",
    "proc_group::saved_exactly",
    "proc_group::saved_program",
    "proc_group::saved_without_start",
    "proc_group::start_of",
    "proc_group::started_epoch_secs",
    "proc_group::read_of",
    "proc_group::left_of",
    "proc_group::left_of_exactly",
    "proc_group::left_running",
    "proc_group::alive",
    "running::runs",
    "running::signalable",
    "sysinfo::pid_alive",
];

/// The modules the judges are named by.
const MODULES: [&str; 3] = ["proc_group", "running", "sysinfo"];

/// What follows each `path` in `code`, where it stands as whole names.
fn after<'a>(code: &'a str, path: &'a str) -> impl Iterator<Item = &'a str> {
    let in_a_name = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(path).filter_map(move |(at, _)| {
        let rest = &code[at + path.len()..];
        let whole = !code[..at].ends_with(in_a_name) && !rest.starts_with(in_a_name);
        whole.then_some(rest)
    })
}

/// The names each `module::{…}` in `code` imports from the module itself,
/// as `name`, or `name as other` when renamed.
fn braced(code: &str, module: &str) -> Vec<String> {
    let mut names = Vec::new();
    for rest in after(code, module) {
        let Some(list) = rest.strip_prefix("::{") else {
            continue;
        };
        let (mut depth, mut name) = (0, String::new());
        for c in list.chars() {
            match c {
                '}' if depth == 0 => break,
                ',' if depth == 0 => names.push(std::mem::take(&mut name)),
                _ => name.push(c),
            }
            depth += i32::from(c == '{') - i32::from(c == '}');
        }
        names.push(name);
    }
    (names.iter())
        .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Whether `code` names one of `judges`, by its path or in a brace import.
fn asks_one_of(code: &str, judges: &[&str]) -> bool {
    judges.iter().any(|path| {
        let (module, judge) = path.split_once("::").expect("a judge's path");
        after(code, path).next().is_some()
            || (braced(code, module).iter()).any(|n| n.split(' ').next() == Some(judge))
    })
}

/// Whether `code` takes in a module of the judges' so that a judge could be
/// named without it: all its names at once, or the module by another name.
fn hides_a_judge(code: &str) -> bool {
    let imports = regex::Regex::new(r"\buse\s[^;]*;").unwrap();
    imports.find_iter(code).any(|import| {
        MODULES.iter().any(|module| {
            after(import.as_str(), module)
                .any(|rest| rest.starts_with("::*") || rest.starts_with(" as "))
                || (braced(import.as_str(), module).iter())
                    .any(|n| n == "*" || n.starts_with("self as "))
        })
    })
}

/// #2549: a judge is seen however the file names it: its path, a brace
/// import, one split over lines or renamed, and one of those that judge a
/// pid with no start.
#[test]
fn a_judge_is_seen_however_a_file_names_it() {
    for src in [
        "fn f() { crate::proc_group::saved_exactly(p, s, e); }",
        "use crate::proc_group::{saved_exactly};",
        "use crate::proc_group::{Exact, Saved, saved_exactly as judged};",
        "use crate::proc_group::{\n    Exact,\n    saved_exactly,\n};",
        "use crate::proc_group::{exact::{Exact, same}, read_of};",
        "use crate::{paths, proc_group::{Saved, start_of}};",
        "fn f() { crate::running::runs(p); }",
        "use crate::running::{Signalable, signalable};",
        "fn f() { crate::proc_group::alive(p); }",
        "fn f() { crate::sysinfo::pid_alive(p); }",
        "fn f() { crate::proc_group::left_of_exactly(p, s, e); }",
    ] {
        assert!(asks_one_of(src, &OF_ANY), "not seen: {src}");
    }
    for src in [
        "use crate::proc_group::{Exact, Saved, exact_same};",
        "use crate::proc_group::table::{here, judge};",
        "fn f() { crate::proc_group::own_start_secs(); saved_exactly_as(x); }",
        "fn f(running: &[u32]) { crate::proc_group::commands(running); }",
    ] {
        assert!(!asks_one_of(src, &OF_ANY), "no judge: {src}");
        assert!(!hides_a_judge(src), "hides none: {src}");
    }
    for src in [
        "use crate::proc_group::*;",
        "use crate::proc_group as pg;",
        "use crate::{paths, running as r};",
        "use crate::proc_group::{Exact, *};",
        "use crate::running::{self as r};",
    ] {
        assert!(hides_a_judge(src), "hides a judge: {src}");
    }
}

#[test]
fn every_judge_of_a_saved_pid_says_whose_it_is() {
    let sources = rust_sources(Path::new(env!("CARGO_MANIFEST_DIR")));
    let tests = test_module_files(&sources, is_test_module);
    let mut asking = Vec::new();
    for (path, src) in &sources {
        if !path.starts_with("src/")
            || HOMES.iter().any(|home| path.starts_with(home))
            || is_test_module(path)
            || tests.contains(path)
        {
            continue;
        }
        let code = code_only(&production_half(src));
        assert!(
            !hides_a_judge(&code),
            "{path} takes in a judge's module whole or by another name, which this guard \
             can't follow: import the names it uses"
        );
        let of_a_spyc = asks_one_of(&code, &OF_A_SPYC);
        if of_a_spyc || asks_one_of(&code, &OF_ANY) {
            asking.push((path.as_str(), of_a_spyc));
        }
    }
    asking.sort_unstable();
    let listed: Vec<(&str, bool)> = (JUDGES.iter())
        .map(|(path, whose)| (*path, *whose == Whose::Spyc))
        .collect();
    assert_eq!(
        asking, listed,
        "the files that judge a pid, and whether each asks as of a spyc's \
         (`proc_group::saved_spyc`, `start_of_spyc`), aren't the ones listed: say in \
         `JUDGES` whose pid it is"
    );
}
