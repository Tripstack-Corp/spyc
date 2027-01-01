//! A jar a restore finds while the quit before it still ends it (#2480).
//!
//! A quit asks each program to end, kills one that hasn't, and waits only so
//! long for its exit, so for a while after it a jar can be there with no
//! owner, its program ended by the quit's signal. Taken back, its tab would
//! stand at `ended by signal 15` where its agent should resume; the tab is
//! started again instead, as one whose jar has gone is. Only a session's
//! restore asks (`Spec::after_quit`). A command starts again only where its save
//! says that it was told to end, as a quit's save does (#2788): any other signal
//! is the system's or a `kill`'s, and it may be a deploy. A shell and an agent do
//! no work twice, so they start again whoever sent the signal, unless the save
//! says that they had ended by then. A live tab's jar
//! and one no spyc owned show how their program ended, whatever signal ended it
//! (#2131).
//!
//! Version 1 has no word for a jar told to end, so the exit decides, as the
//! jar gives it over the owner connection the take-back just made. A clock
//! concludes nothing here, and no program is started beside one that may
//! still run: only the jar's own word that it ended starts it again
//! (SPYC-TRAP `jar-never-twice`). A program the quit signalled that hasn't
//! ended yet is taken back as one that runs.
//!
//! A jar on its way out can also be met later still, its socket and lock file
//! gone and its process not (#2680). It can't be asked then, so the program
//! its record names decides: once that one has ended, the jar is waited out
//! and the tab started again, never left to a jar that only has its own end
//! left. While the program runs, or can't be told of, the tab stays detached.

use std::path::Path;
use std::time::{Duration, Instant};

use rustix::process::Signal;
use spyc_jar::client::Client;
use spyc_jar::proto::Msg;

use super::described::Described;
use super::place::{SocketState, socket_state};
use super::take::{self, Back, LET_GO_POLL};
use super::{ADOPT_WAIT, Spec, Watch};
use crate::pane::earlier::Earlier;

/// The signals a quit ends a program by: asked, then killed
/// (`PtyHost::shutdown_reporting`).
const QUITS: [Signal; 2] = [Signal::TERM, Signal::KILL];

/// How long a take-back waits for a jar to say how its program ended, once
/// this process table shows the program gone. Running out concludes nothing:
/// the jar is taken back, and says it later.
const REAP_WAIT: Duration = Duration::from_secs(5);

/// Whether the program of the jar `client` just became the owner of, whose pid
/// is `program`, ended by a signal such as a quit's, as the jar says. The jar is
/// told that its exit was read, so it goes.
pub(super) fn ended_by_quit(client: &mut Client, program: u32) -> anyhow::Result<bool> {
    let quit = exit_of(client, program)?.is_some_and(|exit| is_a_quits(&exit));
    if quit {
        client.send(&Msg::AckExit)?;
    }
    Ok(quit)
}

/// How the program of the jar `client` just became the owner of, whose pid is
/// `program`, ended, as the jar says; `None` while it runs.
pub(super) fn exit_of(client: &mut Client, program: u32) -> anyhow::Result<Option<String>> {
    let until = Instant::now() + REAP_WAIT;
    loop {
        let said = Described::over(client, ADOPT_WAIT)?;
        if let Some(exit) = said.field("exit") {
            return Ok(Some(exit.to_string()));
        }
        if !has_ended(&said, program) || Instant::now() >= until {
            return Ok(None);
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
pub(super) fn gone(spec: &Spec, socket: &Path) -> anyhow::Result<()> {
    let watch = spec.watch.as_ref();
    starts_after_it(spec);
    wait_while(|| socket_state(socket) == SocketState::Live, watch)
}

/// A start that waits for the tab's old jar to go says that it starts the
/// program again then: an upgrade in place waits for it (#2763).
fn starts_after_it(spec: &Spec) {
    if let Some(watch) = spec.watch.as_ref().filter(|_| !spec.only_back) {
        watch.waits_for_its_jar();
    }
}

/// Wait while the tab's last jar `is_there`.
///
/// SPYC-TRAP(jar-never-twice): the tab is asked after each look, the one that
/// finds the jar gone too. A tab closed, or left by a crash, since the look
/// before would start the program beside the same tab opened again.
fn wait_while(is_there: impl Fn() -> bool, watch: Option<&Watch>) -> anyhow::Result<()> {
    loop {
        let there = is_there();
        anyhow::ensure!(
            watch.is_none_or(Watch::wanted),
            "the tab closed while its last jar went"
        );
        if !there {
            return Ok(());
        }
        std::thread::sleep(LET_GO_POLL);
    }
}

/// What taking back the jar at `socket` came to, one that can't be reached and
/// has only its own end left waited out first: its program, which `earlier`
/// tells of, has ended (#2680).
pub(super) fn back(
    spec: &Spec,
    socket: &Path,
    size: (u16, u16),
    earlier: Earlier,
) -> anyhow::Result<Back> {
    loop {
        let back = take::back(spec, socket, size)?;
        let going = matches!(&back, Back::Taken(jarred) if jarred.unreached);
        if !going || spec.retake || !had_ended(earlier) {
            return Ok(back);
        }
        unreached_gone(spec, socket, earlier)?;
        if super::held(Some(socket), spec.adopt_process).is_none() {
            return Ok(Back::Gone);
        }
    }
}

/// Whether the program `earlier` tells of has ended, by its exit seen or by
/// its process: what it left behind may run on, which the start looks for.
fn had_ended(earlier: Earlier) -> bool {
    match earlier {
        Earlier::Ended => true,
        Earlier::Ran { program, .. } => !super::program_runs(program),
        Earlier::None | Earlier::Unknown { .. } | Earlier::Starting { .. } => false,
    }
}

/// Wait for the jar `spec` was to take back at `socket`, its program ended,
/// to go, or to be at `socket` again, when it can be asked.
fn unreached_gone(spec: &Spec, socket: &Path, earlier: Earlier) -> anyhow::Result<()> {
    let watch = spec.watch.as_ref();
    starts_after_it(spec);
    if let Some(watch) = watch {
        watch.say(if earlier.shown_ended().is_err() {
            "Its program has ended but left something running; waiting for its jar to go."
        } else if spec.only_back {
            "Its program has ended; ^a R can start it again once its jar has gone."
        } else {
            "Its program has ended; starting it again once its jar has gone."
        });
    }
    let is_there = || super::unreached(socket, spec.adopt_process).is_some();
    wait_while(is_there, watch)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::os::unix::process::CommandExt as _;

    use spyc_jar::proto::{self, Role};

    use super::*;
    use crate::fork_lock::Fork;
    use crate::pane::jar::AfterQuit;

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

    /// A place under `dir`, and a jar's socket there with its token saved and
    /// its lock held until what's returned with it is dropped.
    fn held_jar(
        dir: &Path,
    ) -> (
        crate::pane::jar::Place,
        std::path::PathBuf,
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
        (place, socket, lock)
    }

    /// The program of a tab as a quit's save names it: told to end, and ended.
    fn told_and_ended() -> Earlier {
        let mut program = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .fork_spawn()
            .expect("spawn cat");
        let named = crate::pane::jar::process_of(program.id()).expect("premise: it runs");
        assert!(program.wait().is_ok(), "its input closed, it ends");
        Earlier::Ran {
            program: named,
            told: true,
            jarred: true,
        }
    }

    /// What a restore goes by for a tab that runs a command, its save saying `saved`.
    fn of_a_command(saved: Earlier) -> AfterQuit {
        AfterQuit {
            saved,
            untold_too: false,
        }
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
        let (place, socket, lock) = held_jar(dir);
        let jar = jar(&socket, 0, &["signal 15"]);
        let (tab, watch) = crate::pane::jar::starting_watched("", Some(&socket), (24, 80));
        let spec = crate::pane::jar::spec_for(Some(place), "jqe", None)
            .unwrap()
            .after_a_quit(Some(of_a_command(told_and_ended())))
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

    /// The tab closed between the last two looks at its jar, gone at the second:
    /// a start there would be met by the same tab opened again, as another jar
    /// that runs its program.
    #[test]
    fn a_tab_closed_just_as_its_last_jar_goes_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let gone_from = dir.path().join("q.sock");
        let (tab, watch) = crate::pane::jar::starting_watched("", Some(&gone_from), (24, 80));
        let place = crate::pane::jar::tests::place_in(dir.path(), "/nonexistent".into());
        let spec = crate::pane::jar::spec_for(Some(place), "jqe", None)
            .unwrap()
            .watched(Some(watch));
        let waits = || {
            let watch = spec.watch.as_ref();
            [
                gone(&spec, &gone_from),
                unreached_gone(&spec, &gone_from, Earlier::Ended),
                crate::pane::jar::ending::clear_for_start(
                    &spec.place,
                    &gone_from,
                    watch,
                    || Ok(()),
                ),
            ]
        };
        assert!(waits().iter().all(Result::is_ok), "premise: the jar went");
        drop(tab);
        let waited = waits();
        assert!(waited.iter().all(Result::is_err), "{waited:?}");
    }

    /// While the jar goes, the tab says a signal ended its program. It never
    /// says a quit did: another's kill can have come before the quit's.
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

    /// Whether a restored tab starts, by what its save says, `saved`.
    /// Its jar was held as the restore looked, so the start is told only that
    /// the program's end wasn't seen (#2494); it is what `serve` makes of it,
    /// and goes once that is done.
    fn starts_after<T>(
        dir: &str,
        saved: AfterQuit,
        serve: impl FnOnce(&Path) -> std::thread::JoinHandle<T>,
    ) -> anyhow::Result<bool> {
        let dir = crate::pane::jar::test_dir::TestDir::new(dir);
        let (place, socket, lock) = held_jar(dir.path());
        let served = serve(&socket);
        let mut spec = crate::pane::jar::spec_for(Some(place), "jqe", None)
            .unwrap()
            .after_a_quit(Some(saved));
        spec.adopt = Some(socket);
        let unseen = Earlier::Unknown {
            told: false,
            saved: false,
            jarred: true,
        };
        let start = std::thread::spawn(move || {
            crate::pane::jar::take_back_or_look(&spec, (24, 80), unseen)
                .map(|found| found.is_continue())
        });
        assert!(served.join().is_ok(), "premise: the jar was asked");
        drop(lock);
        start.join().unwrap()
    }

    /// SPYC-TRAP `jar-never-twice` (#2494): a jar that goes with no word
    /// while a start waits for it may have run a newer program than the save
    /// names. It isn't taken for one whose program a quit ended: the start
    /// stays refused, where that one's goes on.
    #[test]
    fn a_jar_gone_with_no_word_isnt_one_a_quit_ended() {
        let told = of_a_command(told_and_ended());
        let quit = starts_after("jqq", told, |s| jar(s, 0, &["signal 15"]));
        assert!(quit.unwrap(), "premise: after a quit's end the tab starts");
        let gone = starts_after("jqg", told, |s| {
            let listener = UnixListener::bind(s).unwrap();
            std::thread::spawn(move || drop(listener.accept().unwrap()))
        });
        assert!(
            gone.as_ref()
                .is_err_and(|e| crate::pane::earlier::refused(e).is_some()),
            "a program would start beside what the lost jar may have run: {gone:?}"
        );
    }

    /// SPYC-TRAP `jar-never-twice`: a signal ended the program the jar had, a
    /// quit's or, a shell's tab, another's, and the one the save names still runs.
    /// The start looks for that one, and is refused beside it. A program of its own,
    /// leading its group as a tab's does: a look never counts spyc's own process.
    #[test]
    fn a_start_after_a_quits_end_looks_for_the_program_the_save_names() {
        // Ends once its input does, so with the test's process too.
        let mut program = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .fork_spawn()
            .expect("spawn cat");
        for untold_too in [false, true] {
            let saved = Earlier::Ran {
                program: crate::pane::jar::process_of(program.id()).unwrap(),
                told: !untold_too,
                jarred: true,
            };
            let saved = AfterQuit { saved, untold_too };
            let start = starts_after("jqr", saved, |s| jar(s, 0, &["signal 15"]));
            let beside = (start.as_ref().err())
                .and_then(crate::pane::earlier::refused)
                .and_then(|refused| refused.program)
                .map(|program| program.pid);
            assert_eq!(beside, Some(program.id()), "{untold_too}: {start:?}");
        }
        assert!(program.wait().is_ok(), "its input closed, it ends");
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

    /// A program that runs as another user hasn't ended, so its unreached jar
    /// isn't waited out as one with only its own end left.
    #[test]
    fn a_program_that_runs_as_another_user_hadnt_ended() {
        let Some(program) = crate::proc_group::other_user_tests::others_program() else {
            return;
        };
        assert!(!had_ended(Earlier::Ran {
            program,
            told: false,
            jarred: true,
        }));
    }
}
