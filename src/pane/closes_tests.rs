//! The wait for closed programs: done once each has ended, whatever its thread
//! did, and only what wasn't seen to end is named.

use std::time::Duration;

use super::{Closes, Unseen};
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
        record: None,
        record_process: None,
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
