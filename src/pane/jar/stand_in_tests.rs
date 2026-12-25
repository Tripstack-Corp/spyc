//! A jar for tests that runs a real program in this process: the tests of what
//! a tab does need no built `spyc-jar`, and no process of its own for each
//! tab (#1612). The tests below run each on both, so the stand-in can't pass
//! what a real jar fails, nor the other way round.

use std::path::PathBuf;
use std::time::Duration;

use spyc_jar::proto::JarSignal;

use super::Place;
use super::test_dir::TestDir;

/// The `binary` of a place whose jars are stand-ins: no file has the name.
const BINARY: &str = "(a stand-in jar)";

/// A place in `dir` whose jars are stand-ins. `dir` ends what they still run.
pub fn place(dir: &TestDir) -> Place {
    Place {
        binary: PathBuf::from(BINARY),
        ..super::tests::place_in(dir.path(), PathBuf::new())
    }
}

/// A test of a jar's program, run on a real jar and on the stand-in: a fault in
/// spyc's side of the connection must fail both.
macro_rules! on_both {
    ($($(#[$doc:meta])* fn $name:ident($place:ident, $dir:ident) $body:block)*) => {$(
        $(#[$doc])*
        mod $name {
            use super::*;

            fn check($place: &Place, $dir: &TestDir) $body

            #[test]
            fn in_a_real_jar() {
                let dir = TestDir::new("jr");
                let real = crate::pane::jar::test_dir::built_jar();
                check(&crate::pane::jar::tests::place_in(dir.path(), real), &dir);
            }

            #[test]
            fn in_the_stand_in() {
                let dir = TestDir::new("ji");
                check(&place(&dir), &dir);
            }
        }
    )*};
}

#[cfg(test)]
mod checks {
    use super::super::tests::{read_until, recorded_exit, spawn_in};
    use super::*;
    use crate::pane::pty_host::PtyHost;

    /// How often a test looks again, under the hang guard.
    const LOOK_AGAIN: Duration = Duration::from_millis(20);

    fn pid(host: &PtyHost) -> u32 {
        host.process_id().expect("the program's pid")
    }

    fn until(what: &str, done: impl FnMut() -> bool) {
        crate::patience::until(what, LOOK_AGAIN, done);
    }

    /// End `host`'s program with a kill.
    fn end(host: &mut PtyHost) {
        host.signal(JarSignal::Kill).expect("asked of its jar");
        assert_eq!(recorded_exit(host).signal(), Some("signal 9"));
    }

    on_both! {
        /// What's typed reaches the program, which finds its jar by name, and
        /// its last words come before its exit; the socket goes with it.
        fn a_program_reads_prints_and_exits(place, dir) {
            let mut host = spawn_in(
                place,
                "printf \"[$SPYC_JAR_SOCKET]\"; read x; printf \"got:$x\"; exit 3",
                dir.path(),
            )
            .unwrap();
            assert!(host.jarred());
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            read_until(&host, &format!("[{}]", socket.display()));
            host.write_all(b"hi\n").unwrap();
            read_until(&host, "got:hi");
            let status = recorded_exit(&mut host);
            assert_eq!((status.exit_code(), status.signal()), (3, None));
            until("the jar to go", || !socket.exists());
        }

        /// The program's terminal has the tab's size from its start, and each
        /// size after it.
        fn a_program_has_the_tabs_size(place, dir) {
            let mut host = spawn_in(place, "exec sh", dir.path()).unwrap();
            host.write_all(b"echo at:$(stty size)\n").unwrap();
            read_until(&host, "at:24 80");
            host.resize(31, 97).unwrap();
            host.write_all(b"echo at:$(stty size)\n").unwrap();
            read_until(&host, "at:31 97");
            end(&mut host);
        }

        /// A signal that ends the program is its exit's.
        fn a_signal_reaches_the_program(place, dir) {
            let mut host = spawn_in(place, "exec cat", dir.path()).unwrap();
            host.signal(JarSignal::Terminate).unwrap();
            assert_eq!(recorded_exit(&mut host).signal(), Some("signal 15"));
        }

        /// The tab hears which job is in front of its shell, and an interrupt
        /// ends that one alone.
        fn a_job_in_front_is_the_one_interrupted(place, dir) {
            let mut host = spawn_in(place, "exec sh -i", dir.path()).unwrap();
            let shell = pid(&host);
            host.write_all(b"cat\n").unwrap();
            until("the job in front", || {
                host.foreground_pgrp().is_some_and(|front| front != shell)
            });
            host.signal_foreground(JarSignal::Interrupt).unwrap();
            until("the shell back in front", || {
                host.foreground_pgrp() == Some(shell)
            });
            host.write_all(b"echo still:$((1+1))\n").unwrap();
            read_until(&host, "still:2");
            end(&mut host);
        }

        /// A program that prints more than a jar lets it get ahead goes on as
        /// the tab reads it: three times the window, its end after it.
        fn a_flood_past_the_window_all_comes(place, dir) {
            let mut host = spawn_in(
                place,
                "head -c 3145728 /dev/zero | tr '\\0' x; printf 'all:%s' of-it",
                dir.path(),
            )
            .unwrap();
            let got = read_until(&host, "all:of-it");
            assert_eq!(got.matches('x').count(), 3 << 20);
            assert_eq!(recorded_exit(&mut host).exit_code(), 0);
        }

        /// A program runs on once its owner has gone, and its jar says it has
        /// none.
        fn a_program_outlives_its_owner(place, dir) {
            let host = spawn_in(place, "exec cat", dir.path()).unwrap();
            let program = pid(&host);
            let socket = host.jar_socket().expect("its socket").to_path_buf();
            let says = |key: &str| {
                let said = spyc_jar::client::describe(&socket).unwrap_or_default();
                said.into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
            };
            assert_eq!(says("owner").as_deref(), Some("connected"));
            host.sever_jar();
            until("the jar to have no owner", || {
                says("owner").is_some_and(|owner| owner.starts_with("none"))
            });
            assert!(crate::running::runs(program), "the program went with it");
            assert_eq!(says("program_pid"), Some(program.to_string()));
        }

        /// A tab that is closed ends its program.
        fn a_closed_tabs_program_ends(place, dir) {
            let mut host = spawn_in(place, "exec cat", dir.path()).unwrap();
            let program = pid(&host);
            host.shutdown(Duration::from_millis(500));
            until("the program to end", || !crate::running::runs(program));
        }
    }
}
