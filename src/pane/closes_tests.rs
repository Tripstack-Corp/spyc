//! The wait for closed programs: done once each has ended, whatever its thread
//! did, and only what wasn't seen to end is named.

use std::time::Duration;

use super::{Closes, FarBound, Unseen};
use crate::pane::pty_host::{PtyHost, PtySpec};
use crate::test_programs::{ignores_terminate_until, sh_c};

/// A host whose program ignores the ask to end.
fn deaf(dir: &std::path::Path) -> PtyHost {
    let command = ignores_terminate_until(&dir.join("never")).replace('\'', "\"");
    PtyHost::spawn(PtySpec {
        command: &sh_c(&format!("echo $$ > {}/ran; {command}", dir.display())),
        rows: 24,
        cols: 80,
        cwd: dir,
        env: &[],
        project_env: &[],
        shell: None,
        term: "dumb",
        nudge_winch: false,
        debug_dump: false,
        exec_replace: true,
        capture_launch_env: false,
        jar: None,
        earlier: crate::pane::earlier::Earlier::None,
        forget: crate::pane::earlier::Forget::default(),
        keep_unfinished: false,
    })
    .expect("start the program on a PTY")
}

/// Each program is killed and reaped once the wait returns, and none is named.
#[test]
fn a_wait_returns_once_every_closed_program_has_ended() {
    let closes = Closes::default();
    let mut pids = Vec::new();
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    for (n, dir) in dirs.iter().enumerate() {
        let host = deaf(dir.path());
        let ran = dir.path().join("ran");
        crate::patience::until("the program to run", Duration::from_millis(10), || {
            std::fs::read_to_string(&ran).is_ok_and(|s| s.ends_with('\n'))
        });
        pids.push(i32::try_from(host.process_id().unwrap()).unwrap());
        closes.end_off_loop(Duration::from_millis(50), format!("tab {n}"), host.into());
    }
    assert_eq!(closes.wait(), [] as [Unseen; 0]);
    assert_eq!(closes.going(), [] as [String; 0]);
    for pid in pids {
        assert!(!crate::running::runs(pid), "{pid} runs on");
    }
}

/// A thread that panics is done too: a wait for it would hold a quit for good.
#[test]
fn a_close_whose_thread_panics_holds_no_wait() {
    let closes = Closes::default();
    let going = closes.begin("tab x".into(), None);
    let thread = std::thread::spawn(move || {
        let _going = going;
        panic!("as the test asks");
    });
    assert!(thread.join().is_err());
    assert_eq!(closes.wait(), [] as [Unseen; 0]);
}

/// With no thread to be had for it, a close kills its program at once and
/// names it, as nobody saw its end.
#[test]
fn a_close_with_no_thread_to_be_had_kills_and_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let closes = Closes::default();
    let host = deaf(dir.path());
    let ran = dir.path().join("ran");
    crate::patience::until("the program to run", Duration::from_millis(10), || {
        std::fs::read_to_string(&ran).is_ok_and(|s| s.ends_with('\n'))
    });
    let pid = host.process_id().expect("it runs");
    crate::threads::with_no_threads(|| {
        closes.end_off_loop(Duration::from_mins(1), "tab x".into(), host.into());
    });
    assert_eq!(closes.going(), [] as [String; 0]);
    let named = closes.wait();
    assert!(
        named.len() == 1 && named[0].what.contains("tab x"),
        "{named:?}"
    );
    let pid = i32::try_from(pid).unwrap();
    crate::patience::until("its end", Duration::from_millis(5), || {
        !crate::running::runs(pid)
    });
}

/// With no thread to ask its host on, a tab there is named as one that may
/// run on.
#[test]
fn a_tab_on_another_host_with_no_thread_to_ask_there_is_named() {
    let saved = crate::state::sessions::SavedRemote {
        host: "buildbox".into(),
        instance: "5d41402abc4b2a76".into(),
        socket: "/run/user/1000/spyc/j.sock".into(),
    };
    let far = super::FarTab::from_saved(
        "tab",
        &saved,
        std::path::Path::new("~/src"),
        crate::state::sessions::SavedProgramState::Running,
    );
    let closes = Closes::default();
    crate::threads::with_no_threads(|| closes.end_far("tab x".into(), far));
    assert_eq!(closes.going(), [] as [String; 0]);
    let named = closes.wait();
    assert!(
        named.len() == 1
            && named[0].what.contains("tab x")
            && named[0].what.contains("buildbox")
            && named[0].what.contains("no thread"),
        "{named:?}"
    );
}

/// A quit's bound on another host begins once nothing of this machine is left, and leaves
/// only the host that is slow.
#[test]
fn the_bound_on_a_slow_host_begins_once_only_far_programs_are_left() {
    let bound = Duration::from_millis(300);
    let closes = Closes::default();
    let here = closes.begin("tab here".into(), None);
    let quick = closes.begin("tab quick".into(), Some("quick"));
    let slow = closes.begin("tab slow".into(), Some("slow"));
    let ends = std::thread::spawn(move || {
        std::thread::sleep(bound * 2);
        drop(quick);
        drop(here);
    });
    // Asked at each look, once only other hosts' are left.
    let looks = std::cell::Cell::new(0);
    let look = || {
        looks.set(looks.get() + 1);
        false
    };
    let left = closes.wait_within(look, Some(bound));
    ends.join().unwrap();
    assert!(looks.get() > 1, "the first look at the slow host left it");
    assert_eq!(
        left,
        [Unseen {
            what: "tab slow (not waited for after 300ms)".into(),
            unsent: String::new(),
            unavailable: Some("slow".into()),
        }]
    );
    drop(slow);
}

/// What earlier waits spent of a quit's bound is gone from this one, and the user is told
/// the whole.
#[test]
fn a_bound_already_spent_leaves_a_slow_host_at_the_first_look() {
    let closes = Closes::default();
    let _slow = closes.begin("tab slow".into(), Some("slow"));
    let bound = FarBound {
        whole: Duration::from_secs(10),
        rest: Duration::ZERO,
    };
    let looks = std::cell::Cell::new(0);
    let look = || {
        looks.set(looks.get() + 1);
        false
    };
    let left = closes.wait_out(look, Some(bound));
    assert_eq!(looks.get(), 1);
    assert_eq!(left[0].what, "tab slow (not waited for after 10s)");
}
