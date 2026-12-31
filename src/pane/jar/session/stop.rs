//! A start's own jar ended again: its asker stopped waiting, or no longer
//! wants what it runs.

use std::path::Path;
use std::time::Duration;

use super::super::place::Place;
use super::super::{LeftJar, process_of};

/// How long the spyc in a jar that is to end has to end when asked, before
/// its jar kills it.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// End this start's own jar, by the pid it was spawned with, and reap it.
pub(super) fn end_own(jar: &mut spyc_jar::spawn::Child) {
    let _ = jar.kill();
    let _ = jar.wait();
}

/// The asker stopped waiting: end this start's own jar, and say so.
pub(super) fn stop_own(jar: &mut spyc_jar::spawn::Child, name: &str) -> anyhow::Error {
    let pid = jar.id();
    end_own(jar);
    anyhow::anyhow!("stopped waiting for {name}'s jar, and ended it (pid {pid})")
}

/// [`stop_own`], for a jar whose program runs: the jar ends that first, so it
/// writes nothing after what the asker does next. An end not seen is said.
pub(super) fn stop_running(
    jar: &mut spyc_jar::spawn::Child,
    name: &str,
    place: &Place,
    socket: &Path,
) -> anyhow::Error {
    let left = LeftJar {
        socket: socket.to_path_buf(),
        process: process_of(jar.id()),
        program: None,
        tokens: place.tokens.clone(),
        asks: crate::pane::pty_host::Asks::ANY,
    };
    let ended = left.end_its_program(STOP_GRACE, || None);
    let stopped = stop_own(jar, name);
    match ended {
        Ok(_) => stopped,
        Err(e) => stopped.context(format!("the end of its spyc wasn't seen ({e:#})")),
    }
}
