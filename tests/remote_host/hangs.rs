//! A program that hangs as a host is connected (#2690): the connect ends, what
//! hung goes with it, on the host and here, and the next one finishes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::quit::{ENDED, EndsMasters, Spyc, scratch};
use super::ssh_host::{Held, SshHost};
use super::{Far, connect_bounded, connect_through, patience, running, settled_entry};

/// The far side's `name` held, its pid noted in the file this gives.
fn hangs_there(far: &Far, name: &str) -> (Held, PathBuf) {
    let noted = far.host.local_dir().join("hung");
    let note = format!("echo $$ >> '{}' || exit 1", noted.display());
    (far.host.hold_far(name, &note), noted)
}

/// The pids in `noted`, once one is there.
pub fn pids(noted: &Path) -> Vec<i32> {
    let text = || std::fs::read_to_string(noted).unwrap_or_default();
    patience::until("a program to hang", Duration::from_millis(20), || {
        text().ends_with('\n')
    });
    text().lines().map(|pid| pid.parse().unwrap()).collect()
}

pub fn all_end(noted: &Path) {
    for pid in pids(noted) {
        let what = format!("the program that hung, {pid}, to end");
        patience::until(&what, Duration::from_millis(20), || !running::runs(pid));
    }
}

/// A connect with `name` hung on the host ends at `limit`, and leaves nothing of
/// it there; the next one goes by the same connection and finishes.
fn ends_and_goes_on(name: &str, limit: Duration, says: &str) {
    let Some(mut far) = Far::start() else { return };
    let (held, noted) = hangs_there(&far, name);
    let waits = far.ssh.waits;
    (far.ssh.waits.answer, far.ssh.waits.push) = (limit, limit);
    let got = connect_bounded(&far).expect_err("it answered").to_string();
    assert_eq!(got, says, "{}", far.host.said());
    all_end(&noted);
    settled_entry(&far);
    held.remove();
    far.ssh.waits = waits;
    let ready = connect_bounded(&far).unwrap_or_else(|f| panic!("{f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert_eq!(far.host.connections(), 2, "the harness's and spyc's");
}

#[test]
fn a_host_that_hangs_as_it_is_asked_what_it_is_is_given_up() {
    let says = "the host didn't answer within 2 s while asking what it is";
    ends_and_goes_on("uname", Duration::from_secs(2), says);
}

#[test]
fn a_host_that_hangs_during_a_push_is_given_up() {
    let says = "the host didn't answer within 10 s while sending spyc's build";
    ends_and_goes_on("sync", Duration::from_secs(10), says);
}

/// A host too busy to take its temporary file away within a second of the link's end
/// takes it away all the same.
#[test]
fn a_slow_host_still_takes_its_temporary_file_away() {
    let Some(mut far) = Far::start() else { return };
    let held = far.host.hold_far("sync", ":");
    // The clean-up names two files; the sweep before it, one at a time.
    let slow = far.host.hold_far_back_when("rm", "test $# -eq 3");
    let got = connect_through(&mut far, &held, SshHost::kill_link);
    assert!(got.is_err(), "the link was cut: {got:?}");
    slow.wait_began(|| far.host.said());
    // Longer than a hung program is given to end by itself once asked.
    std::thread::sleep(Duration::from_secs(3));
    slow.go();
    assert_eq!(settled_entry(&far), [] as [String; 0]);
}

/// The `ssh` here hangs on `-V`. `Esc` gives the connect up, the host can be
/// tried again at once, `:q` isn't held, and no `ssh` is left.
#[test]
fn esc_gives_up_a_connect_whose_ssh_hangs_and_quitting_ends_it() {
    let Some(host) = SshHost::start() else { return };
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let noted = root.join("hung");
    let before = format!(
        "case \"$*\" in *' -V') echo $$ >> '{}' || exit 1; exec sleep 300;; esac",
        noted.display()
    );
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let spyc = Spyc::start_as(&root, &host, "", &before, spyc, &[]);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    let first = pids(&noted);
    spyc.type_keys(b"\x1b");
    spyc.wait_shown("cancelled");
    all_end(&noted);
    spyc.type_keys(b":remote connect far\r");
    patience::until("a second try", Duration::from_millis(20), || {
        pids(&noted).len() > first.len()
    });
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
    let left: Vec<i32> = (pids(&noted).into_iter())
        .filter(|pid| running::runs(*pid))
        .collect();
    for pid in &left {
        super::quit::end_by_pid(&[u32::try_from(*pid).unwrap()]);
    }
    assert_eq!(left, [] as [i32; 0], "left once spyc ended");
}

/// The same with a host that hangs: what it ran there ends too.
#[test]
fn esc_gives_up_a_connect_whose_host_hangs() {
    let Some(far) = Far::start() else { return };
    let (held, noted) = hangs_there(&far, "uname");
    let (_dir, root) = scratch();
    let _ends = EndsMasters(&root);
    let spyc = Spyc::start(&root, &far.host);
    spyc.wait_shown("\x1b[?2026l");
    spyc.type_keys(b":remote connect far\r");
    held.wait_began(|| far.host.said());
    spyc.type_keys(b"\x1b");
    spyc.wait_shown("cancelled");
    all_end(&noted);
    held.remove();
    spyc.type_keys(b":remote connect far\r");
    spyc.wait_shown("ready, ");
    spyc.type_keys(b":q\r");
    spyc.wait_shown(ENDED);
}
