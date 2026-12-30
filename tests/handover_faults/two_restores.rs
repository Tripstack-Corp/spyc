//! #1882: two `spyc -r` restores of one saved session at once. The spyc
//! that saved it has quit, so a restore takes the session as its own: the
//! file adopted, each tab's program started again. Only one may. The first
//! restore is held with the session read, before it acts on it
//! (`restore.read`), while the second restores the session whole; let go,
//! the first restores a copy, which starts no tab's own program (#1997), and
//! says which spyc took the session.

use super::dead_owner::restore_noted;
use super::detach_window::{crash, hold, ownerless, picker_status, spyc_r_picks, spyc_r_row_in};
use super::ended_tab::to_files;
use super::saved_since::{self, codex_home_saved, quit, starts_of, tabs_saved_by};
use super::*;

/// The point a restore stands at with its session read, before it acts.
const READ: &str = "restore.read";

/// A session of [`TABS`] tabs, each a program that marks its start, whose
/// spyc quit: nothing of it runs. The session's name and the path of its
/// file.
fn saved_by_a_gone_spyc(world: &World) -> (String, PathBuf) {
    let home = world.root.join("hz");
    std::fs::create_dir(&home).unwrap();
    let tab = format!(
        "\"sh -c 'echo $$ $(pwd -P) >> {}; exec cat'\"",
        world.starts_file().display()
    );
    let tabs = vec![tab; TABS].join(", ");
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [{tabs}]\n"),
    )
    .unwrap();
    let dir = world.project("alpha");
    let mut gone = Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &dir),
        &[],
        &[],
    );
    let mine = |m: &Saved| m.pid == Some(gone.pid()) && m.held == TABS;
    eventually(
        "premise: a spyc saves its session",
        || world.saved().iter().any(mine) && world.starts().len() == TABS,
        || gone.tail(),
    );
    let name = (world.saved().into_iter().find(mine)).unwrap().name;
    quit(world, &mut gone);
    let path = session_file(world, &name);
    (name, path)
}

/// The file of session `name`, the one in `world` that names it.
pub fn session_file(world: &World, name: &str) -> PathBuf {
    let dir = world.state().join("spyc/sessions");
    let named = |p: &PathBuf| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| v["name"] == name)
    };
    (std::fs::read_dir(&dir).unwrap().flatten())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "json") && named(p))
        .expect("premise: the session's file")
}

/// The directory a spyc's pauses are in, and the FIFO that holds a restore
/// at [`READ`].
pub fn read_fifo(world: &World) -> (PathBuf, PathBuf) {
    let pauses = fifos(world, "rp", &[READ]);
    let fifo = pauses.join(READ);
    (pauses, fifo)
}

/// A directory `name` with a FIFO for each of the pause points `points`.
pub fn fifos(world: &World, name: &str, points: &[&str]) -> PathBuf {
    let pauses = world.root.join(name);
    std::fs::create_dir(&pauses).unwrap();
    for point in points {
        let fifo = pauses.join(point);
        let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&fifo)
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo {}", fifo.display());
    }
    pauses
}

/// A `-r` spyc that stands at [`READ`] once it has read the session it
/// restores, while the test holds the FIFO in `pauses`.
pub fn spyc_r_held_at_read(world: &World, pauses: &Path) -> Spyc {
    let home = world.home("hx", 0);
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[
            ("SPYC_PAUSE", READ),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    )
}

/// [`spyc_r_held_at_read`], and the FIFO that holds it.
pub fn spyc_r_held(world: &World) -> (Spyc, PathBuf) {
    let (pauses, fifo) = read_fifo(world);
    (spyc_r_held_at_read(world, &pauses), fifo)
}

/// A session whose spyc has gone, picked in two `-r` spycs: X stands with
/// it read while Y restores it, starting its programs and taking its file.
/// Let go, X restores only a copy: the session's file stays Y's, no program
/// of the session starts again, and X says Y's spyc took it.
#[test]
fn of_two_restores_of_one_session_at_once_one_takes_it() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (name, file) = saved_by_a_gone_spyc(&world);
    let name = name.as_str();
    let pauses = world.root.join("rp");
    std::fs::create_dir(&pauses).unwrap();
    let fifo = pauses.join(READ);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    let x = spyc_r_held_at_read(&world, &pauses);
    let mut number = None;
    eventually(
        "the first -r spyc lists the session, its jars asked",
        || {
            number = picker_number(&x.text(), name);
            number.is_some() && !picker_status(&x.text(), name).starts_with("checking")
        },
        || x.tail(),
    );
    x.type_keys(&[number.unwrap()]);
    let gate = hold(&fifo, "the first restore stands with the session read");
    let (y, _, picked) = spyc_r_row_in(&world, name, "hy");
    spyc_r_picks(&world, &y, picked);
    eventually(
        "the second restore starts the session's programs",
        || world.starts().len() >= 2 * TABS,
        || y.tail(),
    );
    drop(gate);
    eventually(
        "the first restore lands, its session saved",
        || world.saved().iter().any(|m| m.pid == Some(x.pid())),
        || x.tail(),
    );
    let owner = serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap())
        .unwrap()["pid"]
        .as_i64();
    assert_eq!(
        owner,
        Some(i64::from(y.pid())),
        "both restores took {name}: its file, {}, is the first's, not the second's; {}",
        file.display(),
        x.tail()
    );
    let tabs = tabs_saved_by(&world, &x);
    assert!(
        tabs.len() == TABS && tabs.iter().all(|t| t["copy_of"].is_string()),
        "the first restore didn't hold each program back: {tabs:?}"
    );
    assert_eq!(
        world.starts().len(),
        2 * TABS,
        "the first restore started the session's programs again beside the second's; {}",
        x.tail()
    );
    // The event log has it whole: the status line cuts a message at the
    // terminal's width, and a host's name can be 60 columns of it.
    let pid = format!("pid {} ", y.pid());
    let events = world.state().join("spyc/events");
    eventually(
        "the first restore says it restored a copy, which the second's spyc took",
        || {
            (std::fs::read_dir(&events).into_iter().flatten().flatten())
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .any(|log| {
                    log.lines().any(|l| {
                        l.contains(&format!("restored a copy of {name}, which"))
                            && l.contains(&pid)
                            && l.contains("took first")
                    })
                })
        },
        || x.tail(),
    );
}

/// A session's spyc is killed while a copy of the session runs, the copy's
/// Codex started fresh in the same directory. The session's own Codex runs
/// on in its jar, its conversation never saved. `spyc -r` of the session
/// takes that Codex back, still running, as it does the session's program,
/// and starts no Codex beside it (#2482).
#[test]
fn a_codex_tab_saved_without_its_conversation_is_taken_back_not_started_afresh() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut owner, name, file) = saved_since::running(&world);
    let (copy, _, number) = spyc_r_row_in(&world, &name, "hc");
    spyc_r_picks(&world, &copy, number);
    let of_copy = |m: &Saved| m.pid == Some(copy.pid());
    eventually(
        "premise: the copy's fresh Codex runs, its session saying in which home",
        || {
            let saved = world.saved();
            let saved = saved.iter().find(|m| of_copy(m));
            starts_of(&world, "codex", false) == 2
                && saved.is_some_and(|m| codex_home_saved(&session_file(&world, &m.name)))
        },
        || format!("{:?}; {}", world.saved(), copy.tail()),
    );
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let tabs = record["projects"][0]["tabs"].as_array().unwrap().clone();
    assert!(
        (tabs.iter()).any(|t| t["agent_kind"] == "codex" && t["agent_session_id"].is_null()),
        "premise: the session doesn't name its Codex's conversation: {tabs:#?}"
    );
    let jars: Vec<PathBuf> = (tabs.iter())
        .map(|t| t["jar_socket"].as_str().unwrap().into())
        .collect();
    let programs: Vec<i32> = (jars.iter())
        .map(|j| answered_pid(j, "program_pid"))
        .collect();
    crash(&mut owner);
    eventually(
        "the session's jars say their owner has gone",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let before = world.starts();
    let (y, _, number) = spyc_r_row_in(&world, &name, "hy");
    y.type_keys(&[number]);
    let restored = restore_noted(&world, &y);
    let opened: Vec<PathBuf> = (tabs_saved_by(&world, &y).iter())
        .map(|t| t["jar_socket"].as_str().unwrap_or("no jar").into())
        .collect();
    assert_eq!(
        opened, jars,
        "the restore left a program of the session running in a jar no spyc owns: {restored}"
    );
    wait_owned(&world, &jars, y.pid());
    for (socket, program) in jars.iter().zip(programs) {
        if let Err(why) = program_held(socket, program) {
            panic!("after the restore: {why}");
        }
    }
    assert_eq!(world.starts(), before, "the restore started a program");
    no_check_fired(&world, "after the restore");
}

/// `:start-held` in `s`, whose project in view has `n` tabs left ended, and
/// its `y`: each has started once.
pub fn start_held(world: &World, s: &Spyc, n: usize) {
    let before = world.starts().len();
    to_files(&s.seen, |keys| s.type_keys(keys));
    let at = s.text().len();
    s.type_keys(b":start-held\r");
    let asks = format!("Start{n}heldtab");
    eventually(
        "spyc asks whether to start the tabs left ended",
        || squeezed(s.text().get(at..).unwrap_or_default()).contains(&asks),
        || s.tail(),
    );
    s.type_keys(b"y");
    eventually(
        "each tab left ended starts",
        || world.starts().len() >= before + n,
        || s.tail(),
    );
    assert_eq!(world.starts().len(), before + n, "{}", s.tail());
}

/// The same two restores after a crash, every jar and program gone with it:
/// neither runs a command again (#2788). The second has each tab ended, the first
/// only a copy, and `:start-held` in the second starts each tab once.
#[test]
fn of_two_restores_after_a_crash_neither_runs_a_command_again() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (name, file) = saved_by_a_gone_spyc(&world);
    let text = std::fs::read_to_string(&file).unwrap();
    let mut saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    for tab in saved["projects"][0]["tabs"].as_array_mut().unwrap() {
        assert!(tab["jar_program"].is_object(), "premise: it ran: {tab}");
        tab["program_state"] = "running".into();
    }
    std::fs::write(&file, saved.to_string()).unwrap();

    let (x, fifo) = spyc_r_held(&world);
    let mut number = None;
    eventually(
        "the first -r spyc lists the session, its jars asked",
        || {
            number = picker_number(&x.text(), &name);
            number.is_some() && !picker_status(&x.text(), &name).starts_with("checking")
        },
        || x.tail(),
    );
    x.type_keys(&[number.unwrap()]);
    let gate = hold(&fifo, "the first restore stands with the session read");
    let (y, _, picked) = spyc_r_row_in(&world, &name, "hy");
    spyc_r_picks(&world, &y, picked);
    let ended = |tabs: &[serde_json::Value]| {
        tabs.len() == TABS && tabs.iter().all(|t| t["program_state"] == "ended")
    };
    eventually(
        "the second restore has each tab ended",
        || ended(&tabs_saved_by(&world, &y)),
        || format!("{:?}; {}", tabs_saved_by(&world, &y), y.tail()),
    );
    drop(gate);
    let copies = tabs_saved_by(&world, &x);
    assert!(
        copies.len() == TABS && copies.iter().all(|t| t["copy_of"].is_string()),
        "the first restore isn't a copy: {copies:?}"
    );
    assert_eq!(world.starts().len(), TABS, "ran again: {}", y.tail());
    start_held(&world, &y, TABS);
}
