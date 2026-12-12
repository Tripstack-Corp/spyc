//! #1614: a jar holds only the fds it was handed. On macOS, Rust marks a
//! socket or pipe close-on-exec only a moment after making it, so a jar
//! another thread starts in that moment is handed it too; a jar lives long,
//! and a connection it holds a copy of never ends for the other side. Here
//! the moment is made to last: spyc holds a file that isn't close-on-exec
//! while it starts a tab's jar. Linux makes each descriptor close-on-exec as
//! it makes it, so there's no such moment there.

use crate::fork_lock::Fork;

use super::jar_start::{built_jar, end, jar_app, jar_says, live_tab, short_dir, tabs};
use std::path::Path;

/// Whether process `pid` holds `path` open.
fn holds(pid: i32, path: &Path) -> bool {
    let out = std::process::Command::new("lsof")
        .args(["-a", "-p", &pid.to_string(), "-Fn"])
        .fork_output()
        .expect("lsof runs");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.strip_prefix('n') == Some(&*path.to_string_lossy()))
}

/// A jar spyc starts while it holds a file that isn't close-on-exec, as a
/// socket is for a moment, doesn't keep that file, nor does its program.
#[test]
fn a_jar_keeps_no_fd_it_wasnt_handed() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let stray = std::fs::canonicalize(dir.path()).unwrap().join("stray");
        let file = std::fs::File::create(&stray).unwrap();
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::empty()).unwrap();
        let program = live_tab(&mut app, dir.path());
        rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::CLOEXEC).unwrap();
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let (jar_holds, program_holds) = (holds(jar, &stray), holds(program, &stray));
        end(&mut app);
        assert!(!jar_holds, "the jar keeps a file it wasn't handed");
        assert!(!program_holds, "its program keeps a file it wasn't handed");
    });
}
