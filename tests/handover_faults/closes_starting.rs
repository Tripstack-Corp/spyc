//! #2468, #2492: spyc goes while a tab closed as it started still has its
//! start on its worker, its jar owned and its program running
//! (`tab.jar-started`). spyc waits for that start and ends its program, and
//! loses or ends no open tab, one whose own start lands meanwhile included.

use super::closes::asks_to_close;
use super::*;

/// A tab's command that notes its start and that only a kill ends.
fn deaf(world: &World) -> String {
    format!(
        "sh -c 'trap \"\" TERM HUP; echo $$ $(pwd -P) >> {} || exit 1; exec cat'",
        world.starts_file().display()
    )
}

/// `exe` run plain, with two deaf tabs whose starts stop at the point.
fn two_starting_tabs(world: &World, exe: &Path) -> Spyc {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = world.home("ha", 0);
    let config = format!(
        "[pane]\njars = true\ntabs = {:?}\n",
        [deaf(world), deaf(world)]
    );
    std::fs::write(home.join(".spycrc.toml"), config).unwrap();
    let a = Spyc::start(world, exe, (&home, &world.project("alpha")), &[], None);
    a.wait_drawn("alpha-files.txt");
    a
}

/// Every event log under `world`, whole.
pub fn noted(world: &World) -> String {
    (std::fs::read_dir(world.state().join("spyc/events")).into_iter())
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect()
}

/// One start held at `point` while the other tab's landed, the log saying
/// `landed` of it: the gate, and the number of the tab still starting.
fn one_still_starts(world: &World, point: &Path, landed: &str) -> (Gate, u8) {
    let mut held = None;
    let mut line = None;
    eventually(
        "one tab's start to stand and the other's to land",
        || {
            held = held.take().or_else(|| opened_to_write(point));
            line = (noted(world).lines())
                .find(|l| l.contains(landed))
                .map(str::to_string);
            held.is_some() && line.is_some() && world.starts().len() == 2
        },
        || noted(world),
    );
    let starting = if line.unwrap().contains("alpha tab 1") {
        2
    } else {
        1
    };
    (held.unwrap(), starting)
}

/// The program of each jar in `world`, by its socket.
fn programs(world: &World) -> BTreeMap<PathBuf, i32> {
    let jars = world.jars().into_iter();
    jars.map(|s| (s.clone(), answered_pid(&s, "program_pid")))
        .collect()
}

/// The session's jar and the spyc it runs, once a `^d` has made them.
fn session_of(world: &World) -> (PathBuf, i32) {
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    (socket, own)
}

/// `^d` while a closed tab's start stands: spyc goes once it has landed and
/// its program has ended, and the session's spyc has the other tab.
#[test]
fn a_detach_ends_a_tab_closed_as_it_started_and_keeps_the_other() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_at("tab.jar-started");
    let mut a = two_starting_tabs(&world, Path::new(env!("CARGO_BIN_EXE_spyc")));
    let (held, starting) = one_still_starts(&world, &point, "tab started: ");
    let tabs = programs(&world);
    asks_to_close(starting, |k| a.type_keys(k), || a.text());
    a.type_keys(b"y\x01k\x04");
    eventually(
        "spyc leaves, or says that it waits for the closed tab",
        || !alive(a.pid()) || noted(&world).contains("a closed tab's start to end"),
        || a.tail(),
    );
    drop(held);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let run_on: Vec<_> = tabs.iter().filter(|(_, p)| alive(**p)).collect();
    let [(kept, program)] = run_on[..] else {
        panic!("not one of the two tabs' programs runs on: {run_on:?} of {tabs:?}");
    };
    let (_, own) = session_of(&world);
    wait_owned(&world, std::slice::from_ref(kept), own);
    assert_eq!(program_held(kept, *program), Ok(()));
    assert_eq!(world.starts().len(), 2, "a program started again");
    no_check_fired(&world, "a ^d with a closed tab's start in flight");
}

/// `:upgrade` in place while a closed tab is still being taken back, and an
/// open new tab's start lands during the wait: the closed one's program ends,
/// and the upgraded spyc has the other two, each started once.
#[test]
fn an_upgrade_keeps_a_new_tab_that_lands_while_a_closed_one_is_awaited() {
    let _turn = Turn::take();
    let (world, point) = World::pausing_spyc_at("tab.jar-started");
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let mut a = two_starting_tabs(&world, &installed);
    eventually(
        "both startup tabs land",
        || {
            drop(opened_to_write(&point));
            noted(&world).matches("tab started: ").count() == 2
        },
        || a.tail(),
    );
    let tabs = programs(&world);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let (socket, own) = session_of(&world);
    let (held, starting) = one_still_starts(&world, &point, "taken back from its jar");
    // A newer install: another file at the path spyc runs from.
    let file = std::fs::File::open(&installed).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    asks_to_close(starting, |k| terminal.type_keys(k), || terminal.text());
    terminal.type_keys(b"y");
    terminal.type_keys(format!("\x01c\x15{}\r\x01k:upgrade\r", deaf(&world)).as_bytes());
    let started = format!("started, pid {own}");
    let upgraded = || noted(&world).matches(started.as_str()).count() >= 2;
    eventually(
        "the new tab's program runs, and spyc says that it waits for the closed tab",
        || {
            let waits = noted(&world).contains("a closed tab's start to end");
            world.starts().len() == 3 && (waits || upgraded())
        },
        || noted(&world),
    );
    drop(held);
    // The upgraded spyc's own starts pass: the point's FIFO has gone.
    std::fs::remove_file(&point).unwrap();
    eventually("the upgraded spyc starts", upgraded, || noted(&world));
    let new = (world.jars().into_iter())
        .find(|s| !tabs.contains_key(s))
        .expect("the new tab's jar runs on");
    let new_program = world.starts()[2].0;
    let owned = |s: &Path| pid_of(s, "owner_pid") == Some(own);
    let closed = |s: &Path| s != new && !owned(s);
    eventually(
        "the upgraded spyc has the open tabs, and the closed one's program ends",
        || {
            owned(&new)
                && tabs
                    .iter()
                    .filter(|(s, p)| closed(s) && !alive(**p))
                    .count()
                    == 1
                && tabs
                    .iter()
                    .filter(|(s, p)| !closed(s) && alive(**p))
                    .count()
                    == 1
        },
        || format!("{tabs:?}, the new one {new:?}: {}", noted(&world)),
    );
    assert_eq!(program_held(&new, new_program), Ok(()));
    assert_eq!(world.starts().len(), 3, "a program started again");
    drop(terminal);
    no_check_fired(&world, "an upgrade with a closed tab's start in flight");
}
