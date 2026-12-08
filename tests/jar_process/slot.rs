//! The Mac's one-run slot: a test process takes it before its first jar or
//! program and holds it while it lives, so two test runs never load the
//! machine at once. Each helper here is this test binary run again, with a
//! `HOME` of the test's own, so the slot it takes is the test's.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;
use crate::fork_lock::Fork;

/// The variable that makes [`a_slot_taking_helper`] do its part: the file
/// it makes while it holds the slot.
const HELPER_MARK: &str = "SPYC_TEST_SLOT_HELPER";

/// Run by [`two_test_processes_never_hold_the_slot_at_once`] in a process
/// of its own: it starts a jar, then marks that it holds the slot until its
/// input ends. Run alone, it does nothing.
#[test]
#[ignore = "a helper another test runs"]
fn a_slot_taking_helper() {
    let Some(mark) = std::env::var_os(HELPER_MARK).map(PathBuf::from) else {
        return;
    };
    let jar = Jar::start(&[], &["/bin/cat"]);
    std::fs::write(&mark, "").expect("mark the slot held");
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    std::fs::remove_file(&mark).expect("unmark the slot");
    drop(jar);
}

/// A helper holding the slot, and what it has said on its standard error.
struct Helper {
    process: Child,
    said: Arc<Mutex<String>>,
}

impl Helper {
    fn start(home: &Path, mark: &Path) -> Self {
        let mut process = Command::new(std::env::current_exe().expect("this test binary"))
            .args([
                "--exact",
                "slot::a_slot_taking_helper",
                "--ignored",
                "--nocapture",
            ])
            .env("HOME", home)
            .env_remove("SPYC_TEST_SLOT_FD")
            .env(HELPER_MARK, mark)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .fork_spawn()
            .expect("start a helper");
        let said = Arc::new(Mutex::new(String::new()));
        let stderr = process.stderr.take().expect("its stderr");
        let heard = Arc::clone(&said);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut heard = heard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                heard.push_str(&line);
                heard.push('\n');
            }
        });
        Self { process, said }
    }

    fn said(&self) -> String {
        self.said
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Let it go: its input ends, and it exits.
    fn let_go(&mut self) {
        drop(self.process.stdin.take());
        self.process.wait().expect("reap the helper");
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The first helper takes the slot; the second, started while the first
/// holds it, says it waits and holds nothing until the first has gone.
#[test]
fn two_test_processes_never_hold_the_slot_at_once() {
    let marks = tempfile::tempdir().expect("tempdir");
    let home = marks.path().join("home");
    std::fs::create_dir(&home).expect("a home");
    let (a_mark, b_mark) = (marks.path().join("a"), marks.path().join("b"));
    let mut a = Helper::start(&home, &a_mark);
    eventually("the first helper to hold the slot", || a_mark.exists());
    let mut b = Helper::start(&home, &b_mark);
    eventually("the second helper to wait, or to hold the slot", || {
        b.said().contains("waiting for the test slot") || b_mark.exists()
    });
    assert!(
        !b_mark.exists(),
        "two test processes held the slot at once; the second said: {}",
        b.said()
    );
    a.let_go();
    eventually(
        "the second helper to hold the slot once the first has gone",
        || b_mark.exists(),
    );
    b.let_go();
}
