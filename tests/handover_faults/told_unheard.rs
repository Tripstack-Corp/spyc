//! A tab's start that fails once its program runs tells the jar it started to
//! end, and forgets that jar's token at once (#2050). A spyc killed before its
//! next save leaves its session naming the tab, and the start's mark the jar
//! and the program: `spyc -r` finds that jar with no token for it. The Kill is
//! still to come here (the jar stands as it reads its owner), or was never
//! sent (Linux: the thread that writes to the jar is traced, and stands from
//! its birth). Linux: the tests read `/proc`.

use std::sync::atomic::{AtomicBool, Ordering};

use nix::sys::ptrace::{self, Options};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;

use super::super::detach_window::{LOOKED, looked};
use super::super::held_sync;
use super::super::kept_for_later::jars_listed;
use super::super::panics::{quit, tokens_alone};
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
/// and leave the writer there; until all of them have ended.
fn hold_the_writer(pid: i32, start: i32, held: &AtomicBool) {
    let name = |tid: i32| {
        std::fs::read_to_string(format!("/proc/{pid}/task/{tid}/comm"))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let unnamed = name(start);
    let mut traced = vec![start];
    while !traced.is_empty() {
        for tid in traced.clone() {
            let at = Pid::from_raw(tid);
            // A thread still to take its name runs to its next system call.
            let on = |signal| {
                if tid == start || name(tid) != unnamed {
                    let _ = ptrace::cont(at, signal);
                } else {
                    let _ = ptrace::syscall(at, signal);
                }
            };
            match waitpid(at, Some(WaitPidFlag::__WALL | WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::PtraceEvent(..)) => {
                    if let Ok(new) = ptrace::getevent(at)
                        && new > 0
                        && Path::new(&format!("/proc/{pid}/task/{new}")).exists()
                    {
                        traced.push(i32::try_from(new).unwrap());
                    }
                    on(None);
                }
                Ok(WaitStatus::PtraceSyscall(_)) if name(tid) == WRITER => {
                    held.store(true, Ordering::SeqCst);
                }
                Ok(WaitStatus::PtraceSyscall(_)) => on(None),
                Ok(WaitStatus::Stopped(_, signal)) => on(Some(signal)),
                Ok(WaitStatus::StillAlive) => {}
                Ok(_) | Err(_) => traced.retain(|t| *t != tid),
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
    eventually(
        "the failed start forgets its jar's token",
        || !tokens_alone(&world).contains(&stem),
        || format!("{:?}\n{}", tokens_alone(&world), a.tail()),
    );
    if let Some(unsent) = &unsent {
        assert!(unsent.holds(), "premise: nothing was sent to the jar");
    } else {
        // The Kill is queued before the token goes; that it was written by now
        // is shown by the program's end once the jar goes on.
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
fn shown_since(s: &Spyc, from: usize) -> String {
    let text = s.seen.lock().unwrap()[from..].to_vec();
    squeezed(&String::from_utf8_lossy(&text))
}

/// The tab `r` restored says its program runs in that jar, which it has no
/// token for: nothing was started, and neither `^a R` nor the look for jars no
/// spyc owns does anything with it. `spyc --jars` lists it.
fn left_to_its_jar(left: &Left, r: &Spyc) {
    let says = |what: &str| shown_since(r, 0).contains(what);
    eventually(
        "the tab says that spyc has no token for its jar, or a program starts",
        || says("thisspychasnotokenforthatjar") || left.world.starts().len() > left.ran,
        || r.tail(),
    );
    let from = r.seen.lock().unwrap().len();
    r.type_keys(b"\x01R");
    eventually(
        "^a R refuses, or a program starts",
        || {
            shown_since(r, from).contains("nothingwasstarted")
                || left.world.starts().len() > left.ran
        },
        || r.tail(),
    );
    eventually(
        "the look for jars no spyc owns lands",
        || looked(&left.world).is_some(),
        || r.tail(),
    );
    assert_eq!(looked(&left.world), Some(format!("{LOOKED}0")));
    let stem = left.jar.file_stem().unwrap().to_string_lossy();
    let listed = jars_listed(&left.world);
    assert!(listed.contains(&*stem), "{listed}");
    assert_eq!(left.world.starts().len(), left.ran, "{}", r.tail());
}

/// The Kill never went: `spyc -r` leaves the program running and says so, its
/// quit and its `^a x` leave it too, and then no session names it.
fn an_unsent_kill_leaves_it_running(again: bool) {
    let _turn = Turn::take();
    let left = a_failed_start_then_a_crash(again, false);
    let mut r = restored(&left.world);
    left_to_its_jar(&left, &r);
    assert!(shown_since(&r, 0).contains("Thistab'sprogramstillrunsinitsjar"));
    r.type_keys(b"\x01x");
    eventually(
        "a save without the closed tab",
        || saved_tabs(&left.world).is_empty(),
        || r.tail(),
    );
    quit(&mut r);
    assert!(alive(left.program), "the program was ended");
    assert_eq!(left.world.starts().len(), left.ran);
    no_check_fired(&left.world, "after the -r");
}

#[test]
fn a_first_start_failed_and_its_kill_unsent_is_left_running() {
    an_unsent_kill_leaves_it_running(false);
}

#[test]
fn a_restart_failed_and_its_kill_unsent_is_left_running() {
    an_unsent_kill_leaves_it_running(true);
}

/// The jar goes on in time and acts on the Kill: the program ends, and the jar
/// stays, its exit kept for an owner none can be. `spyc -r` starts nothing.
fn a_kill_acted_on_leaves_the_jar(again: bool) {
    let _turn = Turn::take();
    let mut left = a_failed_start_then_a_crash(again, true);
    drop(left.stands.take());
    eventually(
        "the program ends",
        || !alive(left.program),
        || format!("{:?}", described(&left.jar, "owner")),
    );
    let r = restored(&left.world);
    left_to_its_jar(&left, &r);
    assert!(running_programs(&left.world).is_empty(), "{}", r.tail());
    assert!(
        matches!(ask(&left.jar, "exit"), Said::Is(Some(_))),
        "the jar went, though nobody took its program's exit"
    );
    no_check_fired(&left.world, "after the -r");
}

#[test]
fn a_first_start_failed_and_its_kill_acted_on_leaves_its_jar() {
    a_kill_acted_on_leaves_the_jar(false);
}

#[test]
fn a_restart_failed_and_its_kill_acted_on_leaves_its_jar() {
    a_kill_acted_on_leaves_the_jar(true);
}

/// The jar stands for longer than an owner may be silent, and then ends that
/// owner's lease with the Kill unread: the program runs on for good. `spyc -r`
/// meanwhile leaves the tab in its session for a later one, starting nothing.
#[test]
fn a_kill_a_jar_reads_too_late_leaves_its_program_running() {
    let _turn = Turn::take();
    let mut left = a_failed_start_then_a_crash(true, true);
    let mut r = restored(&left.world);
    eventually(
        "the -r spyc keeps the tab for a later restore",
        || shown_since(&r, 0).contains("leftaloneandkeptsavedforalaterrestore"),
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
    no_check_fired(&left.world, "after the -r");
}
