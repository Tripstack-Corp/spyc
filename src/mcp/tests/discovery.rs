//! Which MCP sockets discovery removes (#2052): a socket stays while its pid
//! names a process, whoever holds that pid now, and goes once it names none,
//! whatever the file at the socket's name is. Discovery and the start-up sweep
//! judge a socket alike.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::server::{discover_live_socket, discover_spyc};
use super::super::{
    report_stream, root_marker_path_in, socket_path_for, state_dir, sweep_orphan_root_markers,
};
use super::{refusing, touch_root_marker};
use crate::fork_lock::Fork;

/// A live process that is not spyc, ended on drop.
struct Other(std::process::Child);

impl Other {
    fn new() -> Self {
        Self(
            std::process::Command::new("sleep")
                .arg("300")
                .fork_spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A gone spyc's socket and sidecar under `pid`, its listener closed.
fn stale_socket(pid: u32, root: &Path) -> PathBuf {
    touch_root_marker(&state_dir().unwrap(), pid, root);
    let sock = socket_path_for(pid).unwrap();
    refusing(&sock);
    sock
}

/// A live spyc: a listener under this test's pid that takes every connect and
/// holds it until its client closes it, each on a thread of its own as
/// `start_socket_server` does: one that stays open, or whose client a program
/// started meanwhile holds too, keeps none waiting. macOS forgets a stream's peer address
/// once the far end closes, so a connection dropped at once would leave
/// [`peer`] nothing to read.
fn live_spyc(root: &Path) -> PathBuf {
    touch_root_marker(&state_dir().unwrap(), std::process::id(), root);
    let sock = socket_path_for(std::process::id()).unwrap();
    let listener = UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            std::thread::spawn(move || std::io::copy(&mut c, &mut std::io::sink()));
        }
    });
    sock
}

/// The socket a stream reached.
fn peer(s: &UnixStream) -> Option<PathBuf> {
    s.peer_addr()
        .ok()
        .and_then(|a| a.as_pathname().map(Path::to_path_buf))
}

/// Discovery on another thread, its wait bounded so that a hang reports: the
/// socket it reached, if any.
fn discover_within(state: &Path, cwd: &Path) -> Option<PathBuf> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (state, cwd) = (state.to_path_buf(), cwd.to_path_buf());
    std::thread::spawn(move || {
        let got = crate::state::with_state_root(&state, || discover_live_socket(&cwd));
        let _ = tx.send(got.as_ref().and_then(peer));
    });
    let mut got = None;
    crate::patience::until("discovery to answer", Duration::from_millis(10), || {
        got = rx.try_recv().ok();
        got.is_some()
    });
    got.expect("patience::until returns once discovery answered")
}

/// Gone spycs' sockets under pids that other processes hold now are kept, and
/// discovery, and a status hook naming one of them, still reach the live spyc
/// beside them every time.
#[test]
fn a_reused_pids_socket_is_kept_and_the_live_spyc_is_still_found() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        let others: Vec<Other> = (0..4).map(|_| Other::new()).collect();
        let stale: Vec<PathBuf> = others
            .iter()
            .map(|o| stale_socket(o.pid(), project.path()))
            .collect();
        let live = live_spyc(project.path());
        // An agent's proxy, connected for as long as its agent runs.
        let _agent = UnixStream::connect(&live).unwrap();
        for i in 0..200 {
            let s = discover_live_socket(project.path())
                .unwrap_or_else(|| panic!("round {i}: discovery found no spyc"));
            assert_eq!(
                peer(&s).as_deref(),
                Some(live.as_path()),
                "round {i}: discovery reached a socket not the live spyc's"
            );
        }
        let named = stale[0].to_str().unwrap();
        for i in 0..50 {
            let s = report_stream(named, Some("pane"), project.path(), None)
                .unwrap_or_else(|| panic!("hook round {i}: the hook reached no spyc"));
            assert_eq!(
                peer(&s).as_deref(),
                Some(live.as_path()),
                "hook round {i}: the hook reached a socket not the live spyc's"
            );
        }
        for s in &stale {
            assert!(
                s.symlink_metadata().is_ok(),
                "a reused pid's socket was removed: {}",
                s.display()
            );
        }
    });
}

/// Under a gone pid, a regular file, a symlink, a socket no one may connect
/// to and a FIFO at a socket's name are removed, a symlink's target is kept
/// and a directory is left; under a live pid a regular file is kept; and
/// discovery returns, having found no spyc.
#[test]
fn a_gone_pids_file_that_is_not_a_listening_socket_is_removed() {
    use std::os::unix::fs::PermissionsExt;
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("target");
    std::fs::write(&target, b"keep me").unwrap();
    crate::state::with_state_root(state.path(), || {
        let dir = state_dir().unwrap();
        let other = Other::new();
        let named = |pid: u32| {
            touch_root_marker(&dir, pid, project.path());
            socket_path_for(pid).unwrap()
        };
        let file = named(999_999_960);
        std::fs::write(&file, b"x").unwrap();
        let directory = named(999_999_961);
        std::fs::create_dir(&directory).unwrap();
        let link = named(999_999_962);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let fifo = named(999_999_964);
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .fork_status()
                .unwrap()
                .success()
        );
        let mut removed = vec![file, link, fifo];
        // Root connects whatever the mode, so the refused-by-mode case needs
        // another user.
        let held = (!rustix::process::geteuid().is_root()).then(|| {
            let locked = named(999_999_963);
            let held = UnixListener::bind(&locked).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            removed.push(locked);
            held
        });
        let live_file = named(other.pid());
        std::fs::write(&live_file, b"x").unwrap();

        let got = discover_within(state.path(), project.path());
        assert_eq!(got, None, "discovery found a spyc");
        assert!(target.exists(), "discovery removed a symlink's target");
        assert!(directory.is_dir(), "discovery removed a directory");
        assert!(
            live_file.symlink_metadata().is_ok(),
            "a live pid's file was removed"
        );
        for p in &removed {
            assert!(
                p.symlink_metadata().is_err(),
                "a gone pid's {} was kept",
                p.display()
            );
        }
        drop(held);
    });
}

/// #2273: the start-up sweep leaves the word that a live spyc restarts, which
/// `spyc attach` waits by, and takes a gone one's.
#[test]
fn the_start_up_sweep_keeps_a_live_spycs_word_that_it_restarts() {
    use super::super::behind::{mark_in, restarting};
    let state = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        let dir = state_dir().unwrap();
        let other = Other::new();
        let gone = 999_999_951;
        mark_in(&dir, other.pid());
        mark_in(&dir, gone);
        assert!(restarting(other.pid()) && restarting(gone), "premise");
        assert_eq!(sweep_orphan_root_markers(&dir, std::process::id()), 1);
        assert!(restarting(other.pid()), "a live spyc's word was taken");
        assert!(!restarting(gone), "a gone spyc's word was left");
    });
}

/// Discovery and the start-up sweep keep the same sockets, under a live pid, a
/// gone one, 0 and the largest `u32`.
#[test]
fn discovery_and_the_start_up_sweep_keep_the_same_sockets() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    crate::state::with_state_root(state.path(), || {
        let dir = state_dir().unwrap();
        let other = Other::new();
        let pids = [other.pid(), 999_999_950, 0, u32::MAX];
        let set_up = || {
            for &p in &pids {
                touch_root_marker(&dir, p, project.path());
                refusing(&socket_path_for(p).unwrap());
            }
        };
        let kept = || pids.map(|p| socket_path_for(p).unwrap().symlink_metadata().is_ok());
        set_up();
        assert!(discover_live_socket(project.path()).is_none());
        let after_discovery = kept();
        set_up();
        sweep_orphan_root_markers(&dir, std::process::id());
        assert_eq!(
            after_discovery,
            kept(),
            "discovery and the start-up sweep judge a socket differently"
        );
    });
}

/// #2066: the sidecar a killed spyc left for a deeper directory doesn't hide
/// the live spyc rooted above it, however many levels of them there are, and
/// goes with its socket.
#[test]
fn a_gone_spycs_deeper_root_never_hides_a_live_spyc_rooted_above() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let sub = project.path().join("sub");
    let deep = sub.join("deep");
    std::fs::create_dir_all(&deep).unwrap();
    crate::state::with_state_root(state.path(), || {
        let live = live_spyc(project.path());
        let gone = [(999_999_970, &sub), (999_999_971, &deep)];
        let stale = gone.map(|(pid, root)| stale_socket(pid, root));
        assert_eq!(
            discover_within(state.path(), &deep),
            Some(live),
            "a gone spyc's sidecar hid the live one"
        );
        for (sock, (pid, _)) in stale.iter().zip(gone) {
            let sidecar = root_marker_path_in(&state_dir().unwrap(), pid);
            for left in [sock, &sidecar] {
                assert!(
                    left.symlink_metadata().is_err(),
                    "a gone spyc's {} was kept",
                    left.display()
                );
            }
        }
    });
}

/// A deeper spyc whose pid lives and whose socket refuses (macOS's full
/// listen queue) still shadows the one above, a gone one beside it or not: an
/// agent never lands in the parent's spyc because its own was busy.
#[test]
fn a_live_deeper_spyc_that_refuses_still_shadows_the_one_above() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let sub = project.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    crate::state::with_state_root(state.path(), || {
        let _live = live_spyc(project.path());
        let busy = Other::new();
        stale_socket(busy.pid(), &sub);
        assert_eq!(discover_within(state.path(), &sub), None);
        stale_socket(999_999_972, &sub);
        assert_eq!(
            discover_within(state.path(), &sub),
            None,
            "a gone spyc beside a busy one let the parent's in"
        );
        assert!(
            root_marker_path_in(&state_dir().unwrap(), busy.pid()).exists(),
            "a live pid's sidecar was removed"
        );
    });
}

/// A spyc open in the agent's own folder that hasn't its pane doesn't hide the
/// one above that has (#2066): a codex agent, whose proxy is told of no jar,
/// in a folder another spyc is open in too.
#[test]
fn a_deeper_spyc_without_the_pane_does_not_hide_the_one_above_that_has_it() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let sub = project.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    crate::state::with_state_root(state.path(), || {
        let other = Other::new();
        touch_root_marker(&state_dir().unwrap(), other.pid(), &sub);
        let deeper = UnixListener::bind(socket_path_for(other.pid()).unwrap()).unwrap();
        let live = live_spyc(project.path());
        let found = discover_spyc(&sub, &|sock| sock == live);
        assert_eq!(found.as_ref().and_then(peer), Some(live));
        drop(deeper);
    });
}
