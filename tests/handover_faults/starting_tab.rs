//! `^d` while a tab's jar is still starting: the tab's start stands on its
//! worker (`tab.jar-started`), its jar owned and its program running, its
//! worker (`tab.jar-started`), its jar owned and its program running, its
//! pane not yet landed on the loop. spyc waits for it, says so and hands
//! over by itself once the tab has landed, losing nothing. A `:q` there ends
//! the starting tab's program too, once its start lands.

use super::*;

/// What spyc draws while a `^d` waits for a tab whose jar is still starting,
/// words run together: each startup tab runs `sh`.
pub const WAITS: &str = "detach(Escstops):waitingforthetabsh'sjartostart";

/// What spyc drew after its first `at` bytes (`seen`, all it drew), words
/// run together.
pub fn drawn_since(seen: &Mutex<Vec<u8>>, at: usize) -> String {
    let seen = seen.lock().unwrap();
    squeezed(&String::from_utf8_lossy(&seen[at.min(seen.len())..]))
}

/// How many of spyc `pid`'s tabs have landed having started their program.
fn tabs_started(world: &World, pid: i32) -> usize {
    noted_by(world, pid)
        .iter()
        .filter(|l| l.contains("tab started: "))
        .count()
}

/// `tabs` tabs of `a`'s, spyc `pid`, have landed, their programs in their jars.
/// A program runs before its tab lands: until then what is typed into the tab
/// is held, and the tab stops at a `tab.jar-started` made for a later one.
pub fn landed(world: &World, a: &Spyc, pid: i32, tabs: usize) {
    eventually(
        &format!("{tabs} tabs have landed"),
        || tabs_started(world, pid) >= tabs,
        || format!("{:?}\n{}", noted_by(world, pid), a.tail()),
    );
}

/// A plain spyc running [`TABS`] startup tabs, one of whose starts stands at
/// `tab.jar-started` (`landing`, its FIFO): the spyc, the gate that holds
/// the start there, and every jar with its program.
pub fn one_tab_starting(world: &World, landing: &Path) -> (Spyc, Gate, Before) {
    one_tab_starting_in(world, landing, &world.home("ha", TABS))
}

/// [`one_tab_starting`], its tabs those `home` opens.
fn one_tab_starting_in(world: &World, landing: &Path, home: &Path) -> (Spyc, Gate, Before) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let a = Spyc::start(world, spyc, (home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    let jars = TABS;
    let pid = a.pid();
    let mut held = None;
    eventually(
        "a tab's start stands on its worker, not yet landed",
        || {
            held = held.take().or_else(|| opened_to_write(landing));
            held.is_some()
        },
        || a.tail(),
    );
    eventually(
        "every tab's program runs in a jar spyc owns",
        || {
            world.starts().len() == jars
                && world.jars().len() == jars
                && world
                    .jars()
                    .iter()
                    .all(|s| pid_of(s, "owner_pid") == Some(pid))
        },
        || {
            format!(
                "jars {:?}, starts {:?}\n{}",
                world.jars(),
                world.starts(),
                a.tail()
            )
        },
    );
    let every = world
        .jars()
        .into_iter()
        .map(|s| {
            let program = answered_pid(&s, "program_pid");
            (s, program)
        })
        .collect();
    let mut starts = world.starts();
    starts.sort();
    let before = Before {
        jars: every,
        starts,
        owners: Vec::new(),
    };
    (a, held.expect("the held start's gate"), before)
}

/// #2414: a `^d` that meets a tab whose jar is still starting waits for it,
/// saying so, never that the tab runs outside a jar. `Esc` gives the wait up,
/// spyc and its tabs as they were. Asked again, twice, it goes on by itself once
/// the tab has landed, and once only: the session's own jar runs its spyc, which
/// takes back both tabs' jars, each program the one that ran before.
#[test]
fn a_detach_while_a_tabs_jar_starts_waits_for_it_and_goes_on_by_itself() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("tab.jar-started");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, held, before) = one_tab_starting(&world, &landing);
    let pid = a.pid();
    let seen = Arc::clone(&a.seen);
    let mut says = |keys: &[u8], what: &str| {
        let at = seen.lock().unwrap().len();
        a.type_keys(keys);
        eventually(
            &format!("spyc says {what:?}"),
            || {
                let drawn = drawn_since(&seen, at);
                assert!(!drawn.contains("can'tdetach"), "refused: {drawn}");
                assert!(
                    a.child.try_wait().unwrap().is_none(),
                    "spyc left while a tab's jar starts: {}",
                    a.tail()
                );
                drawn.contains(what)
            },
            || {
                format!(
                    "drawn since, words run together: {}",
                    drawn_since(&seen, at)
                )
            },
        );
    };
    says(b"\x04\x04", WAITS);
    says(b"\x1b", "detach:stoppedwaiting");
    assert!(world.sessions().is_empty(), "a wait given up moved spyc");
    says(b"\x04\x04", WAITS);
    a.type_keys(b"\x04");
    assert!(
        tabs_started(&world, pid) < TABS,
        "the held tab landed before its start was let go: {:?}",
        noted_by(&world, pid)
    );
    drop(held);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let own = answered_pid(&world.sessions()[0], "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);
    nothing_lost(&world, &before, "a ^d that waited for a tab");
    no_check_fired(&world, "a ^d that waited for a tab");
}

/// A `:q` while a tab's jar starts ends that tab's program too, as it ends a
/// landed tab's. spyc waits for the held start to land, then ends its program
/// and its jar, and the next spyc's look for jars no spyc owns offers none.
/// Each program answers a poke: one that answers a poke written after its jar
/// let its owner go ran on with no Kill, which fails the test at once
/// (`panics::ran_on_unowned`).
#[test]
fn a_quit_while_a_tabs_jar_starts_ends_that_tabs_program_too() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("tab.jar-started");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = super::panics::answering_home(&world, TABS);
    let (mut a, held, before) = one_tab_starting_in(&world, &landing, &home);
    let jars: Vec<(PathBuf, i32)> = before
        .jars
        .keys()
        .map(|s| (s.clone(), answered_pid(s, "pid")))
        .collect();
    a.type_keys(b":q\r");
    eventually(
        "spyc asks whether to quit",
        || squeezed(&a.text()).contains("quitanyway?[y/N]"),
        || a.tail(),
    );
    a.type_keys(b"y");
    // The start goes on only once spyc has left, or has noted that it waits
    // for the tab still starting: a start let go sooner could land before
    // the quit took it in hand, and prove nothing.
    let pid = a.pid();
    let waits = || {
        noted_by(&world, pid)
            .iter()
            .any(|l| l.contains("quit: waiting for"))
    };
    eventually(
        "spyc leaves, or notes that it waits for the tab still starting",
        || a.child.try_wait().unwrap().is_some() || waits(),
        || format!("spyc noted: {:?}", noted_by(&world, pid)),
    );
    drop(held);
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    let mut poked = Vec::new();
    eventually(
        "every tab's program and jar ends, the one starting at the quit's too",
        || {
            if let Some(fact) = super::panics::ran_on_unowned(&world, &mut poked) {
                panic!("{fact}");
            }
            before.jars.values().all(|p| !alive(*p)) && jars.iter().all(|(_, jar)| !alive(*jar))
        },
        || {
            let left: Vec<_> = jars
                .iter()
                .map(|(s, jar)| {
                    let program = before.jars[s];
                    (
                        s.display().to_string(),
                        program,
                        alive(program),
                        alive(*jar),
                    )
                })
                .filter(|(_, _, program, jar)| *program || *jar)
                .collect();
            format!(
                "still running (socket, program, program runs, jar runs): {left:?}\nspyc said: {}",
                log_of(&world, a.pid())
            )
        },
    );
    // Asked to end first, as a landed tab is: its program ends on that.
    let noted = noted_by(&world, pid);
    assert!(
        noted
            .iter()
            .any(|l| l.ends_with("still starting, ended \u{2014} signal 15")),
        "the quit didn't note that the tab it waited for ended when asked to: {noted:?}"
    );
    let home = world.home("next", 0);
    let next = Spyc::start_with(
        &world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.project("gamma")),
        &[],
        &[("SPYC_DEBUG", "1")],
    );
    let mut said = None;
    eventually(
        "the next spyc's look for jars no spyc owns lands",
        || {
            said = super::detach_window::looked(&world);
            said.is_some()
        },
        || next.tail(),
    );
    assert_eq!(
        said.unwrap(),
        format!("{}0", super::detach_window::LOOKED),
        "the next spyc offered a jar the quit left running: {}",
        next.tail()
    );
    no_check_fired(&world, "a quit while a tab's jar starts");
}
