//! A jar a restore finds while the quit before it still ends it (#2480).
//!
//! A quit asks each program to end, kills one that hasn't, and waits only so
//! long for its exit, so for a while after it a jar can be there with no
//! owner, its program ended by the quit's signal. Taken back, its tab would
//! stand at `[exited signal 15]` where its agent should resume; the tab is
//! started again instead, as one whose jar has gone is. Only a session's
//! restore asks (`Spec::after_quit`): a live tab's jar and one no spyc owned
//! show how their program ended, whatever signal ended it (#2131).
//!
//! Version 1 has no word for a jar told to end, so the exit decides, as the
//! jar gives it over the owner connection the take-back just made. A clock
//! concludes nothing here, and no program is started beside one that may
//! still run: only the jar's own word that it ended starts it again
//! (SPYC-TRAP `jar-never-twice`). A program the quit signalled that hasn't
//! ended yet is taken back as one that runs.

use std::path::Path;
use std::time::{Duration, Instant};

use rustix::process::Signal;
use spyc_jar::client::Client;
use spyc_jar::proto::Msg;

use super::described::Described;
use super::place::{SocketState, socket_state};
use super::{ADOPT_WAIT, Watch, take::LET_GO_POLL};

/// The signals a quit ends a program by: asked, then killed
/// (`PtyHost::shutdown_reporting`).
const QUITS: [Signal; 2] = [Signal::TERM, Signal::KILL];

/// How long a take-back waits for a jar to say how its program ended, once
/// this process table shows the program gone. Running out concludes nothing:
/// the jar is taken back, and says it later.
const REAP_WAIT: Duration = Duration::from_secs(5);

/// Whether the program of the jar `client` just became the owner of, whose
/// pid is `program`, ended by a quit's signal, as the jar says. The jar is
/// told that its exit was read, so it goes.
pub(super) fn ended_by_quit(client: &mut Client, program: u32) -> anyhow::Result<bool> {
    let until = Instant::now() + REAP_WAIT;
    loop {
        let said = Described::over(client, ADOPT_WAIT)?;
        if let Some(exit) = said.field("exit") {
            let quit = is_a_quits(exit);
            if quit {
                client.send(&Msg::AckExit)?;
            }
            return Ok(quit);
        }
        if !has_ended(&said, program) || Instant::now() >= until {
            return Ok(false);
        }
        std::thread::sleep(LET_GO_POLL);
    }
}

/// Whether this process table shows the jar's program gone, though the jar
/// hasn't said so yet.
fn has_ended(said: &Described, program: u32) -> bool {
    program != 0
        && said.is_here()
        && crate::proc_group::start_of(program) == crate::proc_group::Start::Gone
}

/// Whether `exit`, as a jar describes one, is by a quit's signal.
fn is_a_quits(exit: &str) -> bool {
    QUITS
        .iter()
        .any(|signal| exit == format!("signal {}", signal.as_raw()))
}

/// Wait for the jar at `socket`, its program ended and its exit read, to go.
pub(super) fn gone(socket: &Path, watch: Option<&Watch>) -> anyhow::Result<()> {
    while socket_state(socket) == SocketState::Live {
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its last jar went"
        );
        std::thread::sleep(LET_GO_POLL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use spyc_jar::proto::{self, Role};

    use super::*;
    use crate::fork_lock::Fork;

    /// Only the quit's own signals are a quit's end: a program that crashed,
    /// was interrupted, or ended by itself shows how it did.
    #[test]
    fn only_a_quits_signals_start_a_tab_again() {
        for quit in ["signal 15", "signal 9"] {
            assert!(is_a_quits(quit), "{quit}");
        }
        for other in [
            "0",
            "1",
            "15",
            "143",
            "-1",
            "signal 1",
            "signal 2",
            "signal 11",
            "",
        ] {
            assert!(!is_a_quits(other), "{other:?}");
        }
    }

    /// A jar here whose program is `program`: it welcomes one owner, answers
    /// each `Describe` with the next of `exits` (the last again after that),
    /// and gives how many it answered and whether its exit was acknowledged.
    fn jar(
        socket: &Path,
        program: u32,
        exits: &'static [&'static str],
    ) -> std::thread::JoinHandle<(usize, bool)> {
        let listener = UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let _ = proto::read_msg(&mut conn);
            let welcome = Msg::Welcome {
                version: proto::VERSION,
                child_pid: program,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            proto::write_msg(&mut conn, &welcome).unwrap();
            let (mut answered, mut acked) = (0, false);
            while let Ok(Some(msg)) = proto::read_msg(&mut conn) {
                match msg {
                    Msg::Describe => {
                        let mut fields = vec![("pid".into(), std::process::id().to_string())];
                        let exit = exits[answered.min(exits.len() - 1)];
                        if !exit.is_empty() {
                            fields.push(("exit".into(), exit.to_string()));
                        }
                        answered += 1;
                        proto::write_msg(&mut conn, &Msg::Description { fields }).unwrap();
                    }
                    Msg::AckExit => acked = true,
                    _ => {}
                }
            }
            (answered, acked)
        })
    }

    /// What a take-back of a jar whose program is `program`, answering with
    /// `exits`, finds: whether a quit ended it, and [`jar`]'s account.
    fn found(program: u32, exits: &'static [&'static str]) -> (bool, (usize, bool)) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("q.sock");
        let jar = jar(&socket, program, exits);
        let (mut client, _) = Client::connect(&socket, Role::Owner, ADOPT_WAIT, b"t").unwrap();
        let quit = ended_by_quit(&mut client, program).unwrap();
        drop(client);
        (quit, jar.join().unwrap())
    }

    /// A restore's take-back of a jar whose program a signal ended, up to
    /// its exit being read: the tab's stand-in and the take-back, its jar's
    /// lock held until what's returned with them is dropped.
    fn restore_of_an_ended_jar(
        dir: &Path,
    ) -> (
        crate::pane::jar::Jarred,
        std::thread::JoinHandle<anyhow::Result<bool>>,
        crate::pane::jar::client_rule_tests::HeldLock,
    ) {
        let place = crate::pane::jar::Place {
            binary: "/nonexistent".into(),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: crate::pane::jar::place::HOLD,
            repaint_hold: Duration::from_secs(2),
        };
        place.prepare().unwrap();
        let socket = place.socket("jqe");
        crate::pane::jar::tokens::save(&place, &socket, b"t").unwrap();
        let lock = crate::pane::jar::client_rule_tests::HeldLock::of(&socket);
        let jar = jar(&socket, 0, &["signal 15"]);
        let (tab, watch) = crate::pane::jar::starting_watched("", Some(&socket), (24, 80));
        let spec = crate::pane::jar::spec_for(Some(place), "jqe", None)
            .unwrap()
            .after_a_quit(Some(crate::pane::earlier::Earlier::Ended))
            .watched(Some(watch));
        let back = std::thread::spawn(move || {
            crate::pane::jar::take::back(&spec, &socket, (24, 80))
                .map(|back| back.jarred().is_some())
        });
        assert_eq!(jar.join().unwrap(), (1, true), "premise: its exit was read");
        (tab, back, lock)
    }

    /// The tab closes once the ended jar was told its exit was read, that jar
    /// still there, its lock held: the take-back waits for the jar and starts
    /// nothing for a tab that has gone.
    #[test]
    fn a_tab_closed_while_its_ended_jar_goes_starts_nothing() {
        let dir = crate::pane::jar::test_dir::TestDir::new("jqe");
        let (tab, back, _lock) = restore_of_an_ended_jar(dir.path());
        drop(tab);
        let back = back.join().unwrap();
        assert!(
            back.as_ref()
                .is_err_and(|e| e.to_string().contains("the tab closed")),
            "a program would start for a closed tab, its last jar still there: {back:?}"
        );
    }

    /// While the jar goes, the tab says a signal ended its program. It never
    /// says a quit did: a program killed after a crash is started again too.
    #[test]
    fn a_tab_whose_jar_ends_says_a_signal_ended_its_program() {
        use std::io::Read as _;
        let dir = crate::pane::jar::test_dir::TestDir::new("jqs");
        let (tab, back, lock) = restore_of_an_ended_jar(dir.path());
        let mut screen = tab.master.try_clone_reader().unwrap();
        drop(lock);
        assert!(!back.join().unwrap().unwrap(), "premise: the jar has gone");
        drop(tab);
        let mut said = String::new();
        let _ = screen.read_to_string(&mut said);
        assert!(
            said.contains(
                "Its program was ended by a signal before this restore; starting it again once \
                 its jar has gone."
            ),
            "the tab said {said:?}"
        );
    }

    /// A program that has ended, its jar not yet saying so (it hasn't
    /// collected the exit), is asked about again until the jar gives the
    /// exit, and the jar is told it was read. One that runs is taken back at
    /// the first answer, and a crash's exit is left for the tab to show.
    #[test]
    fn a_jar_that_hasnt_said_its_programs_end_is_asked_until_it_does() {
        let mut ended = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        let gone = ended.id();
        let _ = ended.wait();
        assert_eq!(found(gone, &["", "", "signal 15"]), (true, (3, true)));
        assert_eq!(found(gone, &["", "signal 11"]), (false, (2, false)));
        let me = std::process::id();
        assert_eq!(found(me, &["", "signal 15"]), (false, (1, false)));
    }
}
