//! Owner ruling 88: a spyc a handover starts knows the spyc it took its
//! session from by that spyc's pid and instance, the instance passed in
//! `SPYC_HANDED_OVER_INSTANCE`. The variable is honoured only with
//! `--handed-over-by` naming the same pid, and no tab's program is given it.

use std::path::Path;

use clap::Parser as _;

use crate::fork_lock::Fork;
use crate::pane::pty_host::PtyHost;

use super::HANDED_OVER_INSTANCE;
use super::take::{taken_for_a_predecessors, took_over_at_start, took_over_from};
use super::tests::{built_jar, place_in, read_until, short_dir, spawn_in};

/// This spyc's start, by its command line `args` and the variable's value
/// in its environment, `value`, as `spyc::run` takes them.
fn started(args: &[&str], value: Option<&str>) {
    let cli = crate::Cli::try_parse_from(args).expect("spyc parses its command line");
    took_over_at_start(cli.handed_over_by, value.map(std::ffi::OsStr::new));
}

/// Owner ruling 88, (a): a spyc started from a tab's shell inherits the
/// variable from the spyc that a handover started, and ignores it: started
/// with no `--handed-over-by`, it took its session from no spyc; with one
/// naming another pid, from that pid's spyc, never the variable's.
#[test]
fn a_spyc_started_from_a_tabs_shell_ignores_the_handed_over_instance() {
    let inherited = "4190011#00000000000000a1";
    started(&["spyc"], Some(inherited));
    assert!(
        !taken_for_a_predecessors(inherited),
        "with no --handed-over-by, {inherited} was taken for a predecessor"
    );
    started(&["spyc", "--handed-over-by", "4190012"], Some(inherited));
    assert!(
        !taken_for_a_predecessors(inherited),
        "with --handed-over-by naming another pid, {inherited} was taken for a predecessor"
    );
    assert!(
        taken_for_a_predecessors("4190012#00000000000000ff"),
        "the pid --handed-over-by names, with no instance of its own, is the predecessor's"
    );
}

/// Owner ruling 88: the variable a handover sets names the predecessor's
/// instance, so a spyc with its pid and another instance is another spyc;
/// one that doesn't parse leaves the predecessor known by its pid alone,
/// as a predecessor of a build before the ruling passes none.
#[test]
fn the_handed_over_instance_names_the_predecessor_with_its_pid() {
    started(
        &["spyc", "--handed-over-by", "4190013"],
        Some("4190013#00000000000000a3"),
    );
    assert!(taken_for_a_predecessors("4190013#00000000000000a3"));
    assert!(
        !taken_for_a_predecessors("4190013#00000000000000b3"),
        "the predecessor's pid with another instance"
    );
    for unread in ["4190014#not-hex", "4190014", "", "x#00000000000000a4"] {
        started(&["spyc", "--handed-over-by", "4190014"], Some(unread));
    }
    started(&["spyc", "--handed-over-by", "4190015"], None);
    for pid in [4_190_014, 4_190_015] {
        assert!(
            taken_for_a_predecessors(&format!("{pid}#00000000000000ff")),
            "{pid}: a predecessor named with no instance is known by its pid"
        );
    }
}

/// A word from before owner ruling 77, `PID@HOST`, names no instance: it is
/// the predecessor's by its pid, whatever instance that predecessor named.
/// A word whose instance isn't hex is no spyc's.
#[test]
fn a_word_with_no_instance_is_the_predecessors_by_its_pid() {
    took_over_from(4_190_016, Some(0xa6));
    assert!(taken_for_a_predecessors("4190016"));
    assert!(!taken_for_a_predecessors("4190016#zz"));
}

/// Names the case [`a_tabs_program_is_never_given_the_handed_over_instance`]
/// runs in a copy of the test binary.
const ALONE: &str = "SPYC_TEST_HANDED_OVER_ALONE";

/// What a tab's program says of the variable: `[unset]` when it hasn't it.
const SAYS: &str = "printf '[%s]' \"${SPYC_HANDED_OVER_INSTANCE-unset}\"; sleep 5";

/// A tab's program on a PTY of spyc's own, as `PtyHost` spawns it.
fn spawn_unjarred(command: &str, cwd: &Path) -> anyhow::Result<PtyHost> {
    PtyHost::spawn(crate::pane::pty_host::PtySpec {
        project_env: &[],
        shell: None,
        command,
        rows: 24,
        cols: 80,
        cwd,
        env: &[],
        term: "dumb",
        nudge_winch: false,
        debug_dump: false,
        exec_replace: false,
        capture_launch_env: false,
        jar: None,
        record: None,
        record_process: None,
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        keep_unfinished: false,
    })
}

/// Owner ruling 88, by run: a spyc a handover started has the variable in
/// its environment, and a program it starts in a tab, in a jar or on a PTY
/// of its own, has it not. Run in a copy of the test binary given it, as
/// that spyc is: a test can't set a variable in its own process.
#[test]
fn a_tabs_program_is_never_given_the_handed_over_instance() {
    let out = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "pane::jar::handed_over_tests::what_a_handed_over_spycs_tabs_are_given",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ALONE, "1")
        .env(HANDED_OVER_INSTANCE, "4190017#00000000000000a7")
        .fork_output()
        .expect("run the case in a process of its own");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("1 passed"), "{said}");
}

/// Run by [`a_tabs_program_is_never_given_the_handed_over_instance`] with
/// the variable set.
#[test]
#[ignore = "run in a process of its own, given the variable"]
fn what_a_handed_over_spycs_tabs_are_given() {
    if std::env::var_os(ALONE).is_none() {
        return;
    }
    assert!(
        std::env::var_os(HANDED_OVER_INSTANCE).is_some(),
        "premise: this process has the variable"
    );
    let dir = short_dir();
    let place = place_in(dir.path(), built_jar());
    let jarred = spawn_in(&place, SAYS, dir.path()).expect("a tab in a jar");
    assert!(jarred.jarred(), "premise: the tab runs in a jar");
    read_until(&jarred, "[unset]");
    let unjarred = spawn_unjarred(SAYS, dir.path()).expect("a tab on spyc's own PTY");
    assert!(!unjarred.jarred(), "premise: the tab runs outside a jar");
    read_until(&unjarred, "[unset]");
}
