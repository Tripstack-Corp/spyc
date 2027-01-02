//! The path macOS gives for a running file that an update has replaced
//! ([`super::image::path_of`]).
#![cfg(target_os = "macos")]

use std::path::Path;
use std::time::Duration;

use super::image::path_of;
use crate::fork_lock::Fork;

/// How often the copy looks whether its folder is there.
const LOOK: Duration = Duration::from_millis(50);
/// The folder of the copy of this test binary that [`stands_in`] keeps running.
const STANDS_IN: &str = "SPYC_TEST_IMAGE_STANDS_IN";

/// What the copy runs: it waits until its folder has gone.
#[test]
#[ignore = "a program for another test"]
fn stands_in() {
    let Some(dir) = std::env::var_os(STANDS_IN) else {
        return;
    };
    while Path::new(&dir).exists() {
        std::thread::sleep(LOOK);
    }
}

/// An update that puts a link where the running file was leads to the new
/// program, which this process doesn't run.
#[test]
fn a_link_put_where_the_running_file_was_isnt_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let (at, newer) = (dir.join("tool"), dir.join("store/tool/9.9.9/tool"));
    std::fs::copy(std::env::current_exe().unwrap(), &at).unwrap();
    std::fs::create_dir_all(newer.parent().unwrap()).unwrap();
    std::fs::write(&newer, b"").unwrap();
    let mut child = std::process::Command::new(&at)
        .args(["--exact", "pane::jar::image_tests::stands_in"])
        .args(["--ignored", "--nocapture", "--test-threads=1"])
        .env(STANDS_IN, &dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .fork_spawn()
        .expect("start the copy");
    let before = path_of(child.id());
    std::fs::remove_file(&at).unwrap();
    std::os::unix::fs::symlink(&newer, &at).unwrap();
    let after = path_of(child.id());
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(before.as_deref(), Some(at.as_path()));
    // macOS may also say that the file has gone.
    assert!(after.as_ref().is_none_or(|now| *now == at), "{after:?}");
}
