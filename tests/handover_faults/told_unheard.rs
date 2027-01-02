//! A tab's start that fails once its program runs tells the jar it started to
//! end, and keeps the jar's token beside its mark, which says so (#2050). A spyc
//! killed before its next save leaves its session naming the tab, and the mark
//! the jar and the program: `spyc -r` sends the Kill again. The Kill is
//! still to come here (the jar stands as it reads its owner), or was never
//! sent (Linux: the thread that writes to the jar is traced, and stands from
//! its birth). Linux: the tests read `/proc`.

use std::sync::atomic::{AtomicBool, Ordering};

use nix::sys::ptrace::{self, Options};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;

use super::super::detach_window::{LOOKED, listed, looked};
use super::super::held_sync;
use super::super::kept_for_later::jars_listed;
use super::super::panics::{quit, tokens_alone};
use super::super::two_restores::spyc_r_held;
use super::*;

/// The thread that writes what spyc sends a jar (`Client::split_queued`).
const WRITER: &str = "jar-outbox";

/// The next thread of its kind that a spyc's start makes, held before it
/// writes anything: nothing that start sends its jar goes, the Kill of one that
/// fails among it, as for a spyc killed before that thread gets to run.
struct Unsent {
    held: Arc<AtomicBool>,
    tracer: Option<std::thread::JoinHandle<()>>,
}

impl Unsent {
    /// Hold the writer of the start of spyc `pid` that stands at the pause
    /// `fifo`, until that spyc ends.
    fn by_the_start_at(pid: i32, fifo: &Path) -> Self {
        let start = held_sync::the_one_at(pid, fifo)[0];
        let held = Arc::new(AtomicBool::new(false));
        let (ready, traced) = mpsc::channel();
        let seen = Arc::clone(&held);
        // A trace is its thread's: every call of it is made there.
        let tracer = std::thread::spawn(move || {
            let options = Options::PTRACE_O_TRACECLONE | Options::PTRACE_O_TRACESYSGOOD;
            ready
                .send(ptrace::seize(Pid::from_raw(start), options))
                .unwrap();
            hold_the_writer(pid, start, &seen);
        });
        traced
            .recv()
            .unwrap()
            .unwrap_or_else(|e| panic!("trace {start}: {e}"));
        Self {
            held,
            tracer: Some(tracer),
        }
    }

    fn holds(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    /// Wait for the trace to end, its spyc gone.
    fn ended(mut self) {
        self.tracer.take().unwrap().join().unwrap();
    }
}

/// Run each thread spyc `pid`'s `start` makes to where it has taken its name,
/// and leave the writer there; until all of them have ended. The thread that
/// makes one stands until then, so the start goes no further than making its
/// writer before that is held.
fn hold_the_writer(pid: i32, start: i32, held: &AtomicBool) {
    let name = |tid: i32| {
        std::fs::read_to_string(format!("/proc/{pid}/task/{tid}/comm"))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let unnamed = name(start);
    // The thread that reaps the jar takes no name: it waits for the jar.
    let reaps = |tid: i32| {
        std::fs::read_to_string(format!("/proc/{pid}/task/{tid}/syscall"))
            .ok()
            .and_then(|said| said.split(' ').next()?.parse().ok())
            .is_some_and(|call| [libc::SYS_wait4, libc::SYS_waitid].contains(&call))
    };
    let mut traced = vec![start];
    // Each new thread, and the one that made it and stands for it.
    let mut makers: Vec<(i32, i32)> = Vec::new();
    while !traced.is_empty() {
        for tid in traced.clone() {
            let at = Pid::from_raw(tid);
            // A thread still to take its name runs to its next system call.
            let run = |tid: i32, signal| {
                if tid == start || name(tid) != unnamed {
                    let _ = ptrace::cont(Pid::from_raw(tid), signal);
                } else {
                    let _ = ptrace::syscall(Pid::from_raw(tid), signal);
                }
            };
            let on = |signal| run(tid, signal);
            let mut settled = |new: i32| {
                makers.retain(|(made, maker)| {
                    if *made == new {
                        run(*maker, None);
                    }
                    *made != new
                });
            };
            match waitpid(at, Some(WaitPidFlag::__WALL | WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::PtraceEvent(..)) => {
                    if let Ok(new) = ptrace::getevent(at)
                        && new > 0
                        && let new = i32::try_from(new).unwrap()
                        && !traced.contains(&new)
                        && Path::new(&format!("/proc/{pid}/task/{new}")).exists()
                    {
                        traced.push(new);
                        makers.push((new, tid));
                    } else {
                        on(None);
                    }
                }
                Ok(WaitStatus::PtraceSyscall(_)) if name(tid) == WRITER => {
                    held.store(true, Ordering::SeqCst);
                    settled(tid);
                }
                Ok(WaitStatus::PtraceSyscall(_)) => {
                    if name(tid) != unnamed || reaps(tid) {
                        settled(tid);
                    }
                    on(None);
                }
                Ok(WaitStatus::Stopped(_, signal)) => on(Some(signal)),
                Ok(WaitStatus::StillAlive) => {}
                Ok(_) | Err(_) => {
                    traced.retain(|t| *t != tid);
                    settled(tid);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What a spyc killed before its next save left of a start that had failed.
struct Left {
    world: World,
    /// The program of the start that failed, and its jar.
    program: i32,
    jar: PathBuf,
    /// Its jar, held as it acts on what its owner sent.
    stands: Option<Gate>,
    /// Programs started so far.
    ran: usize,
}

/// A tab's start fails once its program runs, and spyc is killed before it
/// saves again: a first start, which the save on disk caught going, or `again`,
/// `^a R`'s, where that save names the program before it. The Kill to the new
/// jar is `sent` and not yet acted on, or never sent.
fn a_failed_start_then_a_crash(again: bool, sent: bool) -> Left {
    let mut world = world_pausing_at("jar-spawned,autosave").jars_pausing_at("owner-acts");
    let nth = if again { 2 } else { 1 };
    (world.knobs).push(("SPYC_PANIC_AT", format!("tui.jar-parts.err:{nth}").into()));
    let (mut a, go, saves) = if again {
        let a = one_tab(&world);
        saved_as(&world, "running", &a);
        let (go, saves) = (fifo(&world, "jar-spawned"), fifo(&world, "autosave"));
        restart(&a);
        (a, go, Some(saves))
    } else {
        let go = fifo(&world, "jar-spawned");
        let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
        let (home, dir) = (world.home("ha", 1), world.project("alpha"));
        (
            Spyc::start(&world, spyc, (&home, &dir), &[], None),
            go,
            None,
        )
    };
    let held = hold(&go, "the tab's start stands, its jar running and unasked");
    let saves = saves.unwrap_or_else(|| {
        saved_as(&world, "starting", &a);
        fifo(&world, "autosave")
    });
    let (before, ran) = (saved_tabs(&world), world.starts().len());
    let acts = sent.then(|| world.pause_fifo());
    let unsent = (!sent).then(|| Unsent::by_the_start_at(a.pid(), &go));
    drop(held);
    let stands = acts.map(|acts| hold(&acts, "the new jar stands as it acts on its owner"));
    started(&world, ran + 1, &a);
    let program = world.starts()[ran].0;
    let jar = (world.jars().into_iter())
        .find(|s| pid_of(s, "program_pid") == Some(program))
        .expect("the new program's jar");
    let stem = jar.file_stem().unwrap().to_string_lossy().into_owned();
    let mark = (world.state()).join(format!("spyc/jar-tokens/.{stem}.starting"));
    eventually(
        "the failed start's mark says its jar was told to end",
        || std::fs::read_to_string(&mark).is_ok_and(|said| said.contains("\"told\":true")),
        || format!("{:?}\n{}", tokens_alone(&world), a.tail()),
    );
    assert!(tokens_alone(&world).contains(&stem), "its token went");
    if let Some(unsent) = &unsent {
        assert!(unsent.holds(), "premise: nothing was sent to the jar");
    } else {
        // The Kill is queued once the mark says so; that it was written by now is
        // shown by the program's end once the jar goes on.
        std::thread::sleep(Duration::from_secs(1));
    }
    crash(&mut a);
    if let Some(unsent) = unsent {
        unsent.ended();
    }
    std::fs::remove_file(go).unwrap();
    std::fs::remove_file(saves).unwrap();
    assert_eq!(
        saved_tabs(&world),
        before,
        "premise: no save since the failure"
    );
    assert!(alive(program), "premise: the program runs on");
    world.knobs = vec![("SPYC_DEBUG", "1".into())];
    Left {
        world,
        program,
        jar,
        stands,
        ran: ran + 1,
    }
}

/// What `s` showed since byte `from`, words run together.
pub fn shown_since(s: &Spyc, from: usize) -> String {
    let text = s.seen.lock().unwrap()[from..].to_vec();
    squeezed(&String::from_utf8_lossy(&text))
}

/// `spyc -r` of what `left` names ends its program, then starts the tab: one
/// copy, and never before that end. The look for jars no spyc owns offers none.
fn ends_it_and_starts_one(left: &Left) {
    let mut r = restored(&left.world);
    started(&left.world, left.ran + 1, &r);
    assert!(!alive(left.program), "started beside it: {}", r.tail());
    assert_eq!(running_programs(&left.world).len(), 1, "{}", r.tail());
    eventually(
        "the look for jars no spyc owns lands",
        || looked(&left.world).is_some(),
        || r.tail(),
    );
    assert_eq!(looked(&left.world), Some(format!("{LOOKED}0")));
    r.type_keys(b"\x01k");
    quit(&mut r);
    assert_eq!(left.world.starts().len(), left.ran + 1);
    no_check_fired(&left.world, "after the -r");
}

/// The Kill never went: the program runs until `spyc -r` ends it.
fn an_unsent_kill_is_sent_by_the_restore(again: bool) {
    let _turn = Turn::take();
    let left = a_failed_start_then_a_crash(again, false);
    ends_it_and_starts_one(&left);
}

#[test]
fn a_first_start_failed_and_its_kill_unsent_is_ended_by_the_restore() {
    an_unsent_kill_is_sent_by_the_restore(false);
}

#[test]
fn a_restart_failed_and_its_kill_unsent_is_ended_by_the_restore() {
    an_unsent_kill_is_sent_by_the_restore(true);
}

/// No session names it once its tab's has gone, and the spyc that started it has
/// died: another spyc's look passes it over by what its mark says, and
/// `spyc --jars` lists it, still running.
#[test]
fn no_look_offers_a_dead_spycs_failed_start() {
    let _turn = Turn::take();
    let left = a_failed_start_then_a_crash(false, false);
    std::fs::remove_dir_all(left.world.state().join("spyc/sessions")).unwrap();
    let (home, dir) = (left.world.home("hb", 0), left.world.project("beta"));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let other = Spyc::start(&left.world, spyc, (&home, &dir), &[], None);
    eventually(
        "the look for jars no spyc owns lands",
        || looked(&left.world).is_some(),
        || other.tail(),
    );
    assert_eq!(looked(&left.world), Some(format!("{LOOKED}0")));
    assert!(alive(left.program), "the look ended it");
    let listed = jars_listed(&left.world);
    assert!(listed.contains(&left.program.to_string()), "{listed}");
}

/// What a spyc 3.0.0 leaves of such a start: no token, and a mark that doesn't
/// say it failed. `spyc -r` can't end that program, and its saves, which take
/// the mark, go on naming it.
#[test]
fn a_program_with_no_token_here_stays_named() {
    let _turn = Turn::take();
    let left = a_failed_start_then_a_crash(false, false);
    let stem = left.jar.file_stem().unwrap().to_string_lossy();
    let tokens = left.world.state().join("spyc/jar-tokens");
    let mark = tokens.join(format!(".{stem}.starting"));
    std::fs::remove_file(tokens.join(&*stem)).unwrap();
    let said = std::fs::read_to_string(&mark).unwrap();
    assert!(said.contains(",\"told\":true"), "premise: {said}");
    std::fs::write(&mark, said.replace(",\"told\":true", "")).unwrap();
    let r = restored(&left.world);
    eventually(
        "a save takes the mark",
        || !mark.exists(),
        || format!("{:?}\n{}", saved_tabs(&left.world), r.tail()),
    );
    let tab = saved_tabs(&left.world).remove(0);
    assert_eq!(tab["jar_program"]["pid"], left.program, "{tab}");
    assert_eq!(left.world.starts().len(), left.ran, "{}", r.tail());
    assert!(alive(left.program), "{}", r.tail());
}

/// The jar goes on in time and acts on the Kill: its program ends, and it waits
/// with the exit, which `spyc -r` takes.
fn a_kill_acted_on_starts_the_tab(again: bool) {
    let _turn = Turn::take();
    let mut left = a_failed_start_then_a_crash(again, true);
    drop(left.stands.take());
    eventually(
        "the program ends",
        || !alive(left.program),
        || format!("{:?}", described(&left.jar, "owner")),
    );
    ends_it_and_starts_one(&left);
}

#[test]
fn a_first_start_failed_and_its_kill_acted_on_starts_once_restored() {
    a_kill_acted_on_starts_the_tab(false);
}

#[test]
fn a_restart_failed_and_its_kill_acted_on_starts_once_restored() {
    a_kill_acted_on_starts_the_tab(true);
}

/// The jar stands for longer than an owner may be silent, and then ends that
/// owner's lease with the Kill unread. A `spyc -r` made meanwhile starts nothing
/// and leaves the tab in its session, and one made later ends the program.
#[test]
fn a_kill_a_jar_reads_too_late_is_sent_again() {
    let _turn = Turn::take();
    let mut left = a_failed_start_then_a_crash(true, true);
    let name = session_name(&left.world);
    let mut r = restored(&left.world);
    eventually(
        "the -r spyc keeps the tab for a later restore",
        || shown_since(&r, 0).contains("didn'tanswer,keptsavedforalaterrestore"),
        || r.tail(),
    );
    drop(left.stands.take());
    eventually(
        "the jar lets its dead owner go",
        || matches!(ask(&left.jar, "owner"), Said::Is(Some(o)) if o.starts_with("none")),
        || r.tail(),
    );
    assert_eq!(
        described(&left.jar, "owner_left").as_deref(),
        Some("silent")
    );
    quit(&mut r);
    assert_eq!(running_programs(&left.world), vec![left.program]);
    let (r, _, number) = spyc_r_row_in(&left.world, &name, "hr2");
    r.type_keys(&[number]);
    started(&left.world, left.ran + 1, &r);
    assert!(!alive(left.program), "started beside it: {}", r.tail());
    assert_eq!(running_programs(&left.world).len(), 1, "{}", r.tail());
}

/// The jar stops answering once the tab is picked: `spyc -r` starts nothing, and
/// the tab says that its program was told to end, as a restart that sent the kill
/// itself says it, and never that it runs. Its save and the mark still name that
/// program. Once the jar goes on, `^a R` ends it and starts the tab, and `^a x`
/// in its place (`closes`) leaves the program to the mark, and to `spyc --jars`.
fn an_end_a_restore_doesnt_see(closes: bool) {
    let _turn = Turn::take();
    let left = a_failed_start_then_a_crash(false, false);
    let name = session_name(&left.world);
    let (mut r, fifo) = spyc_r_held(&left.world);
    let number = listed(&r, &name);
    let jar = rustix::process::Pid::from_raw(pid_of(&left.jar, "pid").unwrap()).unwrap();
    let signal = |s| rustix::process::kill_process(jar, s).unwrap();
    r.type_keys(&[number]);
    // The pick asks the jar again, so it stops once that is answered.
    let gate = hold(&fifo, "the restore stands, its jar asked");
    signal(rustix::process::Signal::STOP);
    drop(gate);
    eventually(
        "the tab says its program's end wasn't seen, or a program starts",
        || {
            on_screen(&r.text()).contains("butspycdidn'tseeitend")
                || left.world.starts().len() > left.ran
        },
        || r.tail(),
    );
    assert_eq!(left.world.starts().len(), left.ran, "{}", r.tail());
    let shown = shown_since(&r, 0);
    let runs = shown.contains("stillruns") || shown.contains("stillrunning");
    assert!(!runs, "{}", r.tail());
    saved_as(&left.world, "told_to_end", &r);
    let tab = saved_tabs(&left.world).remove(0);
    eprintln!("the save: {tab}");
    let stem = left.jar.file_stem().unwrap().to_string_lossy();
    let mark = (left.world.state()).join(format!("spyc/jar-tokens/.{stem}.starting"));
    let said = std::fs::read_to_string(&mark).expect("its mark");
    assert!(said.contains(&left.program.to_string()), "{said}");
    if closes {
        r.type_keys(b"\x01x");
        eventually(
            "a save without the tab",
            || saved_tabs(&left.world).is_empty(),
            || r.tail(),
        );
        signal(rustix::process::Signal::CONT);
        r.type_keys(b"u");
        std::thread::sleep(Duration::from_secs(3));
        assert!(alive(left.program), "premise: nothing told it again");
        let said = std::fs::read_to_string(&mark).expect("its mark");
        assert!(said.contains(&left.program.to_string()), "{said}");
        let listed = jars_listed(&left.world);
        assert!(listed.contains(&left.program.to_string()), "{listed}");
        return;
    }
    signal(rustix::process::Signal::CONT);
    r.type_keys(b"\x01R");
    std::thread::sleep(Duration::from_millis(500));
    r.type_keys(b"y");
    started(&left.world, left.ran + 1, &r);
    let token = mark.with_file_name(&*stem);
    assert!(!mark.exists() && !token.exists(), "kept, its end seen");
    assert!(!alive(left.program), "started beside it: {}", r.tail());
    assert_eq!(running_programs(&left.world).len(), 1, "{}", r.tail());
    r.type_keys(b"\x01k");
    quit(&mut r);
}

#[test]
fn an_end_a_restore_doesnt_see_starts_nothing() {
    an_end_a_restore_doesnt_see(false);
}

#[test]
fn a_tab_closed_on_an_end_not_seen_leaves_its_program_named() {
    an_end_a_restore_doesnt_see(true);
}

/// spyc is killed as the failed start's mark says that its jar was told, and the
/// Kill isn't queued: `spyc -r` ends the program and starts the tab. The start
/// failed at `point`.
fn a_crash_before_the_kill_is_queued(point: &str) {
    let _turn = Turn::take();
    let mut world = world_pausing_at("jar-told-marked");
    (world.knobs).push(("SPYC_PANIC_AT", format!("{point}:1").into()));
    let at = fifo(&world, "jar-told-marked");
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, dir) = (world.home("ha", 1), world.project("alpha"));
    let mut a = Spyc::start(&world, spyc, (&home, &dir), &[], None);
    let held = hold(&at, "the failed start's mark says so");
    started(&world, 1, &a);
    saved_as(&world, "starting", &a);
    let program = world.starts()[0].0;
    let mark = (std::fs::read_dir(world.state().join("spyc/jar-tokens")).unwrap())
        .flatten()
        .find(|e| e.file_name().to_string_lossy().ends_with(".starting"))
        .expect("its mark");
    let said: serde_json::Value =
        serde_json::from_slice(&std::fs::read(mark.path()).unwrap()).unwrap();
    assert_eq!(said["start"]["program"]["pid"], program, "{said}");
    crash(&mut a);
    drop(held);
    std::fs::remove_file(at).unwrap();
    assert!(alive(program), "premise: nothing told it to end");
    world.knobs = vec![("SPYC_DEBUG", "1".into())];
    let jar = world.jars().remove(0);
    ends_it_and_starts_one(&Left {
        world,
        program,
        jar,
        stands: None,
        ran: 1,
    });
}

#[test]
fn a_crash_before_the_kill_is_queued_is_ended_by_the_restore() {
    a_crash_before_the_kill_is_queued("tui.jar-parts.err");
}

/// With no connection to send it over.
#[test]
fn a_crash_before_an_unconnected_jar_is_told_is_ended_by_the_restore() {
    a_crash_before_the_kill_is_queued("tui.connect.err");
}
