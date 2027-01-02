//! The library's own starts in a test's process, spyc's `ssh` here, wait for
//! the lock the tests write programs under: a process forked while a test
//! writes its copy of spyc holds the copy open, and Linux won't run it then.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use spyc::remote::{Alive, Hosts, Ssh, Waits, connect};

use super::{NAME, fork_lock, this_build};

/// Dropped under the lock: it lets the library connect, and notes whether its
/// `ssh` ran within a second. A start missed on a slow machine passes; one
/// that waited is never taken for one that didn't.
struct ConnectsMeanwhile {
    go: Sender<()>,
    ran: PathBuf,
    early: Arc<AtomicBool>,
}

impl Drop for ConnectsMeanwhile {
    fn drop(&mut self) {
        let _ = self.go.send(());
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(10));
            if self.ran.exists() {
                self.early.store(true, Ordering::SeqCst);
                break;
            }
        }
    }
}

#[test]
fn the_librarys_ssh_starts_while_no_test_writes_a_program() {
    let dir = tempfile::tempdir().expect("a directory");
    let ran = dir.path().join("ran");
    let program = dir.path().join("ssh");
    fork_lock::write_program(
        &program,
        format!("#!/bin/sh\n: > '{}'\nexit 1\n", ran.display()),
    )
    .expect("an ssh that says it ran");
    let ssh = Ssh {
        program,
        args: Vec::new(),
        env: Vec::new(),
        control_dir: dir.path().to_path_buf(),
        alive: Alive {
            interval_secs: 1,
            count: 2,
        },
        compression: true,
        waits: Waits::default(),
    };
    let (go, gone) = std::sync::mpsc::channel();
    let connects = std::thread::spawn(move || {
        gone.recv().expect("the lock is held");
        connect(&Hosts::default(), &ssh, NAME, "far", &this_build).is_ok()
    });
    let early = Arc::new(AtomicBool::new(false));
    fork_lock::drop_unforked(ConnectsMeanwhile {
        go,
        ran: ran.clone(),
        early: Arc::clone(&early),
    });
    assert!(!connects.join().expect("the connect"), "premise: no host");
    assert!(ran.exists(), "premise: its ssh ran");
    assert!(
        !early.load(Ordering::SeqCst),
        "its ssh ran while the lock was held"
    );
}
