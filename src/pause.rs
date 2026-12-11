//! A debug build's pause points, for a test that holds spyc between two steps
//! whose order matters and looks, from another spyc, at what the order
//! protects (the SPYC-TRAPs `jar-start-marked-first` and
//! `jar-look-reads-sessions-last`). As in the jar (`spyc_jar`'s `pause`):
//! spyc stops at a point named in `SPYC_PAUSE` (comma-separated), once per
//! process, when the test has made a FIFO named after it in `SPYC_PAUSE_DIR`.
//! It opens the FIFO to read, which waits until the test opens it to write:
//! the test's open returning says spyc is at the point. Spyc then reads it to
//! its end, which comes when the test closes its end. No clock ends the
//! pause. A release build reads no environment for it.

/// Stop at the pause point `name` when a debug build is asked to.
#[cfg(debug_assertions)]
pub fn at(name: &'static str) {
    use std::os::unix::fs::FileTypeExt;
    use std::sync::{Mutex, PoisonError};
    static PASSED: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let asked = std::env::var("SPYC_PAUSE").unwrap_or_default();
    if !asked.split(',').any(|n| n.trim() == name) {
        return;
    }
    let Some(dir) = std::env::var_os("SPYC_PAUSE_DIR") else {
        return;
    };
    {
        let mut passed = PASSED.lock().unwrap_or_else(PoisonError::into_inner);
        if passed.contains(&name) {
            return;
        }
        passed.push(name);
    }
    let fifo = std::path::Path::new(&dir).join(name);
    if !std::fs::metadata(&fifo).is_ok_and(|m| m.file_type().is_fifo()) {
        return;
    }
    if let Ok(mut test) = std::fs::File::open(&fifo) {
        let _ = std::io::copy(&mut test, &mut std::io::sink());
    }
}

#[cfg(not(debug_assertions))]
pub const fn at(_: &'static str) {}
