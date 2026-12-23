//! #2521: ending the program of a jar that printed more than its window
//! while no spyc owned it. The jar reads its program's terminal only while
//! its owner is less than a window behind, and a new owner starts as far
//! behind as the last one left it: one that asks for nothing already printed
//! says so, or the jar never reads on to the program's exit.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use spyc_jar::pause::Gate;

    use super::super::test_dir::built_jar;
    use super::super::tests::{place_in, short_dir, spawn_in, waited_for};
    use super::super::{Place, end_held, orphans};
    use crate::fork_lock::Fork;
    use crate::test_programs;

    /// Well over a jar's window (1 MiB), and under its ring (4 MiB).
    const AHEAD: u64 = 3_000_000;

    fn described(socket: &Path, key: &str) -> String {
        spyc_jar::client::describe(socket)
            .unwrap_or_default()
            .into_iter()
            .find(|(k, _)| k == key)
            .map_or_default(|(_, v)| v)
    }

    /// How much the program of the jar at `socket` has printed.
    fn printed(socket: &Path) -> u64 {
        let log = described(socket, "log");
        log.split(" printed")
            .next()
            .and_then(|l| l.rsplit(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    /// A tab's jar in `place` running `command`, its spyc gone as a crash
    /// leaves it, once its program has printed [`AHEAD`] bytes with no owner;
    /// `go` is made once it has none.
    fn left_ahead(place: &Place, dir: &Path, command: &str, go: &Path) -> PathBuf {
        let host = spawn_in(place, command, dir).unwrap();
        let socket = host.jar_socket().unwrap().to_path_buf();
        host.sever_jar();
        std::mem::forget(host);
        waited_for("the jar to hear its owner go", || {
            described(&socket, "owner").starts_with("none")
        });
        let before = printed(&socket);
        std::fs::write(go, "").unwrap();
        waited_for("the program to print past the window with no owner", || {
            printed(&socket) >= before + AHEAD
        });
        socket
    }

    /// A discard of a jar whose program printed past the window since its
    /// last spyc, and prints as it ends, sees that end.
    #[test]
    fn a_discard_sees_the_end_of_a_program_that_printed_past_the_window() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let go = dir.path().join("go");
        let command = test_programs::prints_much_then_bye_on_hangup(AHEAD, &go);
        let socket = left_ahead(&place, dir.path(), &command, &go);
        orphans::discard(Some(place), &socket).unwrap();
        waited_for("the discarded jar to go", || !socket.exists());
    }

    /// A discard of a jar whose program ignores the hangup and prints more
    /// than a window before the kill sees its end.
    #[test]
    fn a_discard_sees_the_end_of_a_program_that_goes_on_printing() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        let (go, stop) = (dir.path().join("go"), dir.path().join("stop"));
        let command = test_programs::floods_until(&stop, &dir.path().join("rounds"));
        let socket = left_ahead(&place, dir.path(), &command, &go);
        orphans::discard(Some(place), &socket).unwrap();
        waited_for("the discarded jar to go", || !socket.exists());
    }

    /// A `spyc-jar` in `dir` that stops between two reads of its program's
    /// output each time `dir/output-logged` is there.
    fn jar_held_between_reads(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let jar = dir.join("held-jar");
        crate::fork_lock::write_file(
            &jar,
            format!(
                "#!/bin/sh\nSPYC_JAR_PAUSE=output-logged SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
                dir.display(),
                built_jar().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&jar, std::fs::Permissions::from_mode(0o755)).unwrap();
        jar
    }

    /// A restart that ends the program of a jar no spyc owned, printing as
    /// the restart takes the jar, sees its end. The jar is held between two
    /// reads as the restart comes: what it reads next waits on the restart.
    #[test]
    fn a_restart_sees_the_end_of_a_program_that_printed_past_the_window() {
        let dir = short_dir();
        let place = place_in(dir.path(), jar_held_between_reads(dir.path()));
        let (go, stop) = (dir.path().join("go"), dir.path().join("stop"));
        let command = test_programs::floods_until(&stop, &dir.path().join("rounds"));
        let socket = left_ahead(&place, dir.path(), &command, &go);
        let point = dir.path().join("output-logged");
        let made = std::process::Command::new("mkfifo")
            .arg(&point)
            .fork_status()
            .unwrap();
        assert!(made.success());
        let mut held = None;
        waited_for("the jar held between two reads", || {
            held = Gate::open_now(&point).ok();
            held.is_some()
        });
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let socket = socket.clone();
            std::thread::spawn(move || {
                let _ = tx.send(end_held(&place, &socket, None, None, None));
            });
        }
        waited_for("the restart to own the jar", || {
            described(&socket, "owner").starts_with("connected")
        });
        // Passed freely from here on.
        std::fs::remove_file(&point).unwrap();
        drop(held);
        let mut ended = None;
        waited_for("the restart to see its program's end", || {
            ended = ended.take().or_else(|| rx.try_recv().ok());
            ended.is_some()
        });
        ended.unwrap().unwrap();
        assert!(!socket.exists(), "the jar ran on");
    }
}
