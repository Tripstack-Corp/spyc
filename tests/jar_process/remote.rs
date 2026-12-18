//! What a jar on another host needs to say for itself (#2182). spyc reaches
//! such a jar through an ssh forward, which accepts a connection whether or
//! not the jar behind it lives, and it can read neither the jar's processes
//! nor its files: so the jar says what spyc would otherwise look up on its
//! own machine, and its own commands answer what a forward can't.

use std::path::Path;
use std::process::{Command, Stdio};

use super::*;

/// What `spyc-jar probe SOCKET` printed, and whether it exited 0.
fn probe(socket: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_spyc-jar"))
        .arg("probe")
        .arg(socket)
        .stdin(Stdio::null())
        .fork_output()
        .expect("run spyc-jar probe");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// J4: `spyc-jar probe`, run where the jar runs, reads the jar's lock (R32b)
/// as spyc reads it locally: `held` while the jar lives, however busy;
/// `free` once it has gone, its lock file left behind; `none` where no jar
/// took a lock, which concludes nothing. A forward always answers, so this
/// is how a busy remote jar is told from a gone one.
#[test]
fn a_probe_tells_a_live_jar_from_a_gone_one_by_its_lock() {
    let mut jar = Jar::start(&[], &["/bin/cat"]);
    let _owner = jar.connect(Role::Owner);
    assert_eq!(
        probe(&jar.socket),
        (true, "held\n".to_string()),
        "a running jar"
    );
    let never = jar.dir.path().join("never.sock");
    assert_eq!(
        probe(&never),
        (true, "none\n".to_string()),
        "where no jar ever ran"
    );
    jar.process.kill().expect("kill the jar");
    let _ = jar.process.wait();
    assert!(
        jar.socket.with_extension("sock.lock").exists(),
        "premise: a killed jar leaves its lock file"
    );
    eventually("the probe to say the killed jar is gone", || {
        probe(&jar.socket) == (true, "free\n".to_string())
    });
}
