//! #1965: `:detach project` lets the moved jars go before the spyc in the
//! new session's own jar takes them back. A spyc started in between finds
//! them with no owner, and offers none of them as jars no spyc owns: `d` and
//! `Y` there would end the moved tabs' programs, and `r` would take them
//! from the new session.
//!
//! `^d` and `:upgrade` open the same window, and are held in it the same
//! way. The look reads the jars before the saved sessions, and the order is
//! held too: a look stopped between its two reads (`orphans-between-reads`)
//! while a detach lets its jars go, and a look that found the jars with no
//! owner but reads the sessions only once their taker has saved the moved
//! session as its own, a running spyc's.
//!
//! #2037: a session a handover gives to the spyc in its own jar is that
//! spyc's once the jar runs, and `:detach project` and `:detach tab` start
//! that jar before they let any jar go, as `^d` does. `spyc -r` started then
//! marks it `running` and restores only a copy, which names none of its
//! jars, and the session's own spyc takes them all. Each window here holds
//! that spyc at `app.new`, the jars let go and none taken back. A running
//! spyc's session holds a jar no spyc owns only while that spyc, asked,
//! doesn't say it doesn't hold it: once the spyc that took a session's jars
//! from it has ended, the session's spyc says so, a new spyc offers them,
//! and `r` there takes the same programs back.
//!
//! A session saved as no running spyc's is taken, too, while a live spyc
//! still owns a jar it names: `spyc -r` before its jar starts
//! (`detach.jar-starting`, `move.jar-starting`) restores only a copy. And
//! `spyc -r` of a crashed detaching spyc's session leaves what the moved
//! session's spyc took to it.

use super::*;

/// The line a spyc's debug log (`SPYC_DEBUG`) gives its look for jars no
/// spyc owns once it lands, the count after it.
pub const LOOKED: &str = "orphan jars: the look offers ";

/// The line in this world's debug logs that starts with [`LOOKED`]: only
/// the third spyc here writes one.
pub fn looked(world: &World) -> Option<String> {
    std::fs::read_dir(world.state().join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .find_map(|text| {
            text.lines()
                .find(|l| l.starts_with(LOOKED))
                .map(str::to_string)
        })
}

/// Whether the jar at `socket` says it has no owner, asked until it answers.
pub fn ownerless(socket: &Path) -> bool {
    matches!(ask(socket, "owner"), Said::Is(Some(o)) if o.starts_with("none"))
}

/// A spyc started while `:detach project alpha` stands with every moved
/// jar let go and the spyc in the new session's own jar held before it takes
/// any back offers none of them; let go on, that spyc takes each back, its
/// program the one that ran.
#[test]
fn a_spyc_started_mid_detach_offers_none_of_the_moved_jars() {
    assert!(
        include_str!("../../src/app/orphan_jars.rs")
            .contains(&format!("spyc_debug!(\"{LOOKED}{{offered}}\")")),
        "src/app/orphan_jars.rs no longer logs {LOOKED:?}, which this test reads"
    );
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, before, gate, moved) = detach_held(&world, &go);
    let c = third_spyc(&world, "gamma", false);
    c.wait_drawn("gamma-files.txt");
    let said = its_look(&world, &c);
    assert_eq!(
        said,
        format!("{LOOKED}0"),
        "a spyc started while :detach handed the moved jars over offered them as no \
         spyc's; {}",
        c.tail()
    );
    detach_ends(&world, &a, gate, &moved);
    nothing_lost(
        &world,
        &before,
        "a spyc started while :detach handed jars over",
    );
    assert!(
        !squeezed(&c.text()).contains("nospycowns"),
        "the third spyc offered jars no spyc owns: {}",
        c.tail()
    );
    no_check_fired(&world, "after the detach");
}

/// The point between the look's two reads.
const FOUND: &str = "orphans-between-reads";

/// The third spyc's pause points' directory (`SPYC_PAUSE_DIR`).
fn third_pauses(world: &World) -> PathBuf {
    world.root.join("cp")
}

/// The FIFO that holds the third spyc's look between its reads.
fn found_fifo(world: &World) -> PathBuf {
    let dir = third_pauses(world);
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join(FOUND);
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&fifo)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo {}", fifo.display());
    fifo
}

/// The FIFO opened to write once a spyc stands at its pause: the spyc stays
/// there until the [`Gate`] drops.
pub fn hold(fifo: &Path, what: &str) -> Gate {
    let mut gate = None;
    eventually(
        what,
        || {
            gate = gate.take().or_else(|| opened_to_write(fifo));
            gate.is_some()
        },
        String::new,
    );
    gate.unwrap()
}

/// #2246: a spyc held at a pause goes on once the test lets it go, though
/// another process holds the FIFO's write end too, as one another test's
/// thread started while the gate was open does until it execs: on a loaded
/// Mac that exec, of a binary just copied, waits on the system's scan of it.
#[test]
fn a_spyc_let_go_at_its_pause_goes_on_while_a_started_process_holds_the_gate_too() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 0);
    let alpha = world.project("alpha");
    let a = Spyc::start(&world, spyc, (&home, &alpha), &[], None);
    let gate = hold(&go, "the spyc stands at app.new");
    let copy = gate.file().try_clone().unwrap();
    let _holder = Ended(
        std::process::Command::new("/bin/sleep")
            .arg("600")
            .stdin(std::process::Stdio::null())
            .stdout(copy)
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .unwrap(),
    );
    drop(gate);
    a.wait_drawn("alpha-files.txt");
}

/// A process a test started, killed and reaped when it drops, however the
/// test ends.
struct Ended(std::process::Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `jars` are named by a session saved as no running spyc's, and each says
/// it has no owner.
fn handed_over(world: &World, jars: &[PathBuf], when: &str) {
    let saved = world.saved();
    assert!(
        !jars.is_empty()
            && saved
                .iter()
                .any(|m| m.pid.is_none() && jars.iter().all(|j| m.jars.contains(j))),
        "premise ({when}): a session saved as no running spyc's names {jars:?}: {saved:?}"
    );
    eventually(
        &format!("premise ({when}): every moved jar says it has no owner"),
        || jars.iter().all(|s| ownerless(s)),
        || {
            format!(
                "{:?}",
                jars.iter()
                    .map(|s| described(s, "owner"))
                    .collect::<Vec<_>>()
            )
        },
    );
}

/// A third spyc in `project`, its home with no tabs, logging its look
/// (`SPYC_DEBUG`) and, when `between`, stopping between the look's reads
/// (`SPYC_PAUSE`, its FIFO from [`found_fifo`]): at none of the world's
/// points.
fn third_spyc(world: &World, project: &str, between: bool) -> Spyc {
    let home = world.home("hc", 0);
    let dir = world.project(project);
    let pauses = third_pauses(world);
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &dir),
        &[],
        &[
            ("SPYC_DEBUG", "1"),
            ("SPYC_PAUSE", if between { FOUND } else { "none-such" }),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ],
    )
}

/// The third spyc's look line, once it lands.
fn its_look(world: &World, c: &Spyc) -> String {
    let mut said = None;
    eventually(
        "the third spyc's look for jars no spyc owns lands",
        || {
            said = looked(world);
            said.is_some()
        },
        || c.tail(),
    );
    said.unwrap()
}

/// Spyc A in alpha and beta, `:detach project alpha` standing with every
/// moved jar let go and the spyc in the moved session's own jar held at
/// `app.new`, where the world pauses, before it takes anything: A, what ran
/// before, the gate holding that spyc, and the moved jars, each said to have
/// no owner.
fn detach_held(world: &World, fifo: &Path) -> (Spyc, Before, Gate, Vec<PathBuf>) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let a = Spyc::start(world, spyc, (&home, &alpha), &[], None);
    drop(hold(fifo, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(world, &[(a.pid(), 2 * TABS)]);
    a.type_keys(b":detach project alpha\r");
    let gate = hold(fifo, "the moved session's spyc stands at app.new");
    let moved: Vec<PathBuf> = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .map_or_default(|m| m.jars);
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session names alpha's jars"
    );
    handed_over(world, &moved, "the detach held");
    (a, before, gate, moved)
}

/// Let the detach go on: the moved session's own spyc takes every moved
/// jar back, its program the one that ran.
fn detach_ends(world: &World, a: &Spyc, gate: Gate, moved: &[PathBuf]) -> i32 {
    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    wait_owned(world, moved, taker);
    taker
}

/// A look stopped between its two reads (`orphans-between-reads`) from
/// before the detaching spyc starts until `:detach project alpha` stands
/// with every moved jar let go ([`detach_held`]): it read the jars before
/// any was let go, and the sessions
/// after the moved one was saved, so it offers none. Read the other way
/// round, it would offer both.
#[test]
fn a_look_held_between_its_reads_offers_none_of_a_detachs_jars() {
    let _turn = Turn::take();
    let (world, go_a) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let _ = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--version")
        .fork_output();
    let go_c = found_fifo(&world);
    let c = third_spyc(&world, "gamma", true);
    let gate_c = hold(&go_c, "the third spyc's look stands between its reads");
    let (a, before, gate_a, moved) = detach_held(&world, &go_a);
    drop(gate_c);
    let said = its_look(&world, &c);
    assert_eq!(
        said,
        format!("{LOOKED}0"),
        "a look that read the jars before the detach let them go offered them; {}",
        c.tail()
    );
    detach_ends(&world, &a, gate_a, &moved);
    nothing_lost(&world, &before, "a look held between its reads");
    no_check_fired(&world, "after the detach");
}

/// A look that found the moved jars with no owner, stopped there until the
/// moved session's own spyc has taken them and saved that session as its
/// own, reads them in a running spyc's session, and offers none of them.
#[test]
fn a_look_that_found_the_jars_before_their_taker_took_them_offers_none() {
    let _turn = Turn::take();
    let (world, go_a) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let _ = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--version")
        .fork_output();
    let (a, before, gate_a, moved) = detach_held(&world, &go_a);
    let go_c = found_fifo(&world);
    let c = third_spyc(&world, "gamma", true);
    let gate_c = hold(&go_c, "the third spyc's look has found the moved jars");
    let taker = detach_ends(&world, &a, gate_a, &moved);
    eventually(
        "the moved session saved as its own spyc's, and as no running spyc's no more",
        || {
            let saved = world.saved();
            saved
                .iter()
                .any(|m| m.pid == Some(taker) && moved.iter().all(|j| m.jars.contains(j)))
                && !saved
                    .iter()
                    .any(|m| m.pid.is_none() && moved.iter().any(|j| m.jars.contains(j)))
        },
        || format!("{:?}", world.saved()),
    );
    drop(gate_c);
    let said = its_look(&world, &c);
    assert_eq!(
        said,
        format!("{LOOKED}0"),
        "a look that found the moved jars before their taker took them offered them; {}",
        c.tail()
    );
    nothing_lost(&world, &before, "a look held while the taker took the jars");
    assert!(
        !squeezed(&c.text()).contains("nospycowns"),
        "the third spyc offered jars no spyc owns: {}",
        c.tail()
    );
    no_check_fired(&world, "after the detach");
}

/// `^d` in a plain spyc, the session's own spyc held at `app.new`, before
/// it takes anything back: a spyc started then offers none of the jars.
#[test]
fn a_spyc_started_mid_ctrl_d_offers_none_of_its_jars() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let mut a = Spyc::start(&world, spyc, (&home, &alpha), &[], None);
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let before = running(&world, &[(a.pid(), TABS)]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let gate = hold(&go, "the session jar's spyc stands at app.new");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    handed_over(&world, &jars, "^d held");
    let c = third_spyc(&world, "gamma", false);
    let said = its_look(&world, &c);
    assert_eq!(
        said,
        format!("{LOOKED}0"),
        "a spyc started while ^d handed the jars over offered them; {}",
        c.tail()
    );
    drop(gate);
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        String::new,
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    wait_owned(&world, &jars, taker);
    nothing_lost(&world, &before, "a spyc started mid ^d");
    no_check_fired(&world, "after the ^d");
}

/// `:upgrade` in a session's own jar, the upgraded image held at `app.new`,
/// after the exec and before it takes anything back: a spyc started then
/// offers none of the jars. An `:upgrade` hands its new image no knob
/// (`spyc_jar::knobs`), so the install it runs is a stand-in that asks the
/// image for `app.new` itself.
#[test]
fn a_spyc_started_mid_upgrade_offers_none_of_its_jars() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let image = bin.join("spyc-image");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &image).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let mut a = Spyc::start(&world, &installed, (&home, &alpha), &[], None);
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let before = running(&world, &[(a.pid(), TABS)]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    drop(hold(&go, "the session jar's spyc stands at app.new"));
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);
    let new = bin.join("spyc.new");
    write_program(
        &new,
        format!(
            "#!/bin/sh\nexport SPYC_PAUSE=app.new SPYC_PAUSE_DIR='{}'\nexec '{}' \"$@\"\n",
            go.parent().unwrap().display(),
            image.display()
        ),
    )
    .unwrap();
    std::fs::rename(&new, &installed).unwrap();
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    let gate = hold(&go, "the upgraded image stands at app.new");
    handed_over(&world, &jars, ":upgrade held");
    let c = third_spyc(&world, "gamma", false);
    let said = its_look(&world, &c);
    assert_eq!(
        said,
        format!("{LOOKED}0"),
        "a spyc started while :upgrade handed the jars over offered them; {}",
        c.tail()
    );
    drop(gate);
    drop(terminal);
    wait_owned(&world, &jars, own);
    nothing_lost(&world, &before, "a spyc started mid :upgrade");
    no_check_fired(&world, "after the :upgrade");
}

/// Kill `s`, as a crash ends a spyc, and wait for its end.
pub fn crash(s: &mut Spyc) {
    let pid = s.pid();
    let p = rustix::process::Pid::from_raw(pid).expect("a pid");
    rustix::process::kill_process(p, rustix::process::Signal::KILL).expect("kill -KILL");
    let status = s.exit();
    assert!(
        status.signal().is_some_and(|s| s.starts_with("Killed")),
        "spyc {pid} wasn't killed: {status:?}"
    );
}

/// A `^d` hands the spyc it starts its own save, never the newest under its
/// name: A and C go by one name; A's `^d` saves A's session and starts its
/// jar, whose spyc stands at `app.new`; C then saves under the name, later,
/// and crashes. Let go, the spyc in A's jar restores A's save and takes back
/// A's jars.
#[test]
fn a_ctrl_d_restores_its_own_save_not_a_newer_crashed_one_under_its_name() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (home_a, alpha) = (world.home("ha", TABS), world.project("alpha"));
    let mut a = Spyc::start(&world, spyc, (&home_a, &alpha), &[], None);
    drop(hold(&go, "A stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let (home_c, gamma) = (world.home("hc", TABS), world.project("gamma"));
    let mut c = Spyc::start(&world, spyc, (&home_c, &gamma), &[], None);
    drop(hold(&go, "C stands at app.new"));
    c.wait_drawn("gamma-files.txt");
    let before = running(&world, &[(a.pid(), TABS), (c.pid(), TABS)]);
    let a_jars: Vec<PathBuf> = before
        .jars
        .keys()
        .filter(|s| pid_of(s, "owner_pid") == Some(a.pid()))
        .cloned()
        .collect();
    assert_eq!(a_jars.len(), TABS, "premise: A's jars");
    for s in [&a, &c] {
        s.type_keys(b":name SAME_NAME\r");
        eventually(
            "the session takes the name",
            || squeezed(&s.text()).contains("sessionname:SAME_NAME"),
            || s.tail(),
        );
    }
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "A's ^d failed: {}", a.tail());
    let gate = hold(&go, "the spyc in A's session jar stands at app.new");
    let a_saved = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none() && m.name == "SAME_NAME")
        .unwrap_or_else(|| {
            panic!(
                "premise: A's ^d saved SAME_NAME as no running spyc's: {:?}",
                world.saved()
            )
        });
    // A save's epoch counts whole seconds: C's comes in a later one.
    eventually(
        "a second after A's save",
        || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .is_ok_and(|d| d.as_secs() > a_saved.epoch)
        },
        String::new,
    );
    let delta = world.project("delta");
    c.type_keys(b" n\x15");
    c.type_keys(format!("{}\r", delta.display()).as_bytes());
    c.wait_drawn("delta-files.txt");
    let c_pid = c.pid();
    eventually(
        "C saves under SAME_NAME after A's ^d",
        || {
            world
                .saved()
                .iter()
                .any(|m| m.pid == Some(c_pid) && m.name == "SAME_NAME" && m.epoch > a_saved.epoch)
        },
        || format!("{:?}", world.saved()),
    );
    crash(&mut c);
    drop(gate);
    let socket = {
        eventually(
            "A's session jar runs",
            || world.sessions().len() == 1,
            String::new,
        );
        world.sessions().remove(0)
    };
    let taker = answered_pid(&socket, "program_pid");
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "the spyc in A's session jar draws a project",
        || {
            let t = terminal.text();
            ["alpha-files.txt", "gamma-files.txt", "delta-files.txt"]
                .iter()
                .any(|f| t.contains(f))
        },
        || terminal.text(),
    );
    let t = terminal.text();
    assert!(
        t.contains("alpha-files.txt")
            && !t.contains("gamma-files.txt")
            && !t.contains("delta-files.txt"),
        "the spyc A's ^d started restored a newer save under its name (C's, crashed), not the one A handed it"
    );
    wait_owned(&world, &a_jars, taker);
    for j in &a_jars {
        if let Err(why) = program_held(j, before.jars[j]) {
            panic!("A's jar after the restore: {why}");
        }
    }
    no_check_fired(
        &world,
        "a ^d's restore beside a crashed save under its name",
    );
}

/// What the `-r` picker draws on session `name`'s row just after the
/// name, squeezed: its status column, `running` or blank, then its age.
pub fn picker_status(text: &str, name: &str) -> String {
    let Some(at) = text.rfind(name).map(|at| at + name.len()) else {
        return String::new();
    };
    let end = (at + 80..text.len().min(at + 120))
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(text.len());
    squeezed(&text[at..end])
}

/// `spyc -r` while a handover gives session `name` to the spyc in its own
/// jar, held before that spyc takes anything: the picker marks it
/// `running`, and picked, it is restored as a copy, whose own saved session
/// names none of `jars`. The `-r` spyc.
pub fn spyc_r_restores_a_copy(world: &World, name: &str, jars: &[PathBuf]) -> Spyc {
    let home = world.home("hd", 0);
    let d = Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PAUSE", "none-such")],
    );
    let (status, number) = judged_row(&d, name);
    assert!(
        status.starts_with("running"),
        "the -r picker offers {name}, which a handover gives the spyc in its own jar, as no \
         spyc's: its row goes on {status:?}; {}",
        d.tail()
    );
    d.type_keys(&[number]);
    eventually(
        "the -r spyc saves what it restored",
        || world.saved().iter().any(|m| m.pid == Some(d.pid())),
        || d.tail(),
    );
    let its: Vec<PathBuf> = world
        .saved()
        .into_iter()
        .filter(|m| m.pid == Some(d.pid()))
        .flat_map(|m| m.jars)
        .collect();
    assert!(
        !jars.iter().any(|j| its.contains(j)),
        "the -r spyc restored {name} as its own, naming its jars {its:?}; {}",
        d.tail()
    );
    d
}

/// Every jar in `before` holds the program it held, and `owner` owns
/// `jars`.
pub fn kept_for(world: &World, before: &Before, jars: &[PathBuf], owner: i32) {
    wait_owned(world, jars, owner);
    for (socket, program) in &before.jars {
        if let Err(why) = program_held(socket, *program) {
            panic!("after the -r spyc's copy: {why}");
        }
    }
}

/// #2037: `^d` in a plain spyc, the spyc in the session's own jar held at
/// `app.new`: `spyc -r` restores only a copy, and the session's spyc takes
/// both jars.
#[test]
fn spyc_r_mid_ctrl_d_restores_only_a_copy() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let mut a = Spyc::start(&world, spyc, (&home, &alpha), &[], None);
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let before = running(&world, &[(a.pid(), TABS)]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let gate = hold(&go, "the session jar's spyc stands at app.new");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    handed_over(&world, &jars, "^d held");
    let name = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap()
        .name;
    let _d = spyc_r_restores_a_copy(&world, &name, &jars);
    drop(gate);
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        String::new,
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    kept_for(&world, &before, &jars, taker);
    no_check_fired(&world, "after the ^d");
}

/// #2037: `:upgrade` in a session's own jar, the upgraded image held at
/// `app.new`: `spyc -r` restores only a copy, and the upgraded spyc takes
/// both jars back. The install the upgrade runs is a stand-in that asks the
/// image for `app.new`, as an `:upgrade` hands its new image no knob.
#[test]
fn spyc_r_mid_upgrade_restores_only_a_copy() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let image = bin.join("spyc-image");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &image).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let mut a = Spyc::start(&world, &installed, (&home, &alpha), &[], None);
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let before = running(&world, &[(a.pid(), TABS)]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    drop(hold(&go, "the session jar's spyc stands at app.new"));
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);
    let new = bin.join("spyc.new");
    write_program(
        &new,
        format!(
            "#!/bin/sh\nexport SPYC_PAUSE=app.new SPYC_PAUSE_DIR='{}'\nexec '{}' \"$@\"\n",
            go.parent().unwrap().display(),
            image.display()
        ),
    )
    .unwrap();
    std::fs::rename(&new, &installed).unwrap();
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    let gate = hold(&go, "the upgraded image stands at app.new");
    handed_over(&world, &jars, ":upgrade held");
    let name = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap()
        .name;
    let _d = spyc_r_restores_a_copy(&world, &name, &jars);
    drop(gate);
    drop(terminal);
    kept_for(&world, &before, &jars, own);
    no_check_fired(&world, "after the :upgrade");
}

/// #2037: `:detach project alpha`, the spyc in the moved session's own jar
/// held at `app.new`, every moved jar let go: `spyc -r` restores only a
/// copy, and the moved session's spyc takes both jars.
#[test]
fn spyc_r_once_a_detached_projects_jar_runs_restores_only_a_copy() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let a = Spyc::start(&world, spyc, (&home, &alpha), &[], None);
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(&world, &[(a.pid(), 2 * TABS)]);
    a.type_keys(b":detach project alpha\r");
    let gate = hold(&go, "the moved session's spyc stands at app.new");
    let moved_session = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .expect("the moved session");
    let moved = moved_session.jars.clone();
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session names alpha's jars"
    );
    handed_over(&world, &moved, ":detach project held");
    let _d = spyc_r_restores_a_copy(&world, &moved_session.name, &moved);
    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    kept_for(&world, &before, &moved, taker);
    no_check_fired(&world, "after the detach");
}

/// #2037: `spyc -r` while `detach` stands at `point`, the moved session
/// saved: the picker marks that session `running` and restores only a copy,
/// whose own saved session names none of its jars, and the moved session's
/// own spyc takes them, each program the one that ran. With `project`, the
/// spyc runs beta too, the project that stays.
fn spyc_r_mid_move_restores_only_a_copy(detach: &[u8], point: &str, project: bool) {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at(point);
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, mut jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    if project {
        let beta = world.project("beta");
        a.type_keys(b" n\x15");
        a.type_keys(format!("{}\r", beta.display()).as_bytes());
        a.wait_drawn("beta-files.txt");
        jars += TABS;
    }
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(detach);
    let gate = hold(&go, &format!("the detaching spyc stands at {point}"));
    let moved_session = world
        .saved()
        .into_iter()
        .find(|m| m.pid != Some(a.pid()))
        .unwrap_or_else(|| panic!("premise: the moved session saved: {:?}", world.saved()));
    let moved = moved_session.jars.clone();
    assert!(
        !moved.is_empty(),
        "premise: the moved session names its jars: {moved_session:?}"
    );
    let _d = spyc_r_restores_a_copy(&world, &moved_session.name, &moved);
    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    kept_for(&world, &before, &moved, taker);
    no_check_fired(&world, "after the detach");
}

/// #2037: `:detach project alpha` held at `move.resaved`, every moved jar
/// let go and this session saved without alpha.
#[test]
fn spyc_r_mid_detach_project_restores_only_a_copy() {
    spyc_r_mid_move_restores_only_a_copy(b":detach project alpha\r", "move.resaved", true);
}

/// #2037: `:detach tab 1` held at `move-tab.resaved`, its jar let go and
/// this session saved without the tab.
#[test]
fn spyc_r_mid_detach_tab_restores_only_a_copy() {
    spyc_r_mid_move_restores_only_a_copy(b":detach tab 1\r", "move-tab.resaved", false);
}

/// #2037: `:detach project alpha` held on its worker once the moved
/// session's own jar runs (`move.jar-started`), before this spyc hears so.
/// Nothing is let go yet: every moved jar is still the detaching spyc's, the
/// spyc in the new jar waits for that spyc to let each go, told which spyc
/// it took the session from, and a key typed meanwhile is dropped. Let go
/// on, that spyc takes both jars, each program the one that ran.
#[test]
fn a_detach_lets_nothing_go_until_its_sessions_jar_runs() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("move.jar-started");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, _) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(&world, &[(a.pid(), 2 * TABS)]);
    a.type_keys(b":detach project alpha\r");
    let gate = hold(
        &go,
        "the detaching spyc's worker stands at move.jar-started",
    );
    for socket in before.jars.keys() {
        assert_eq!(
            answered_owner(socket),
            Some(a.pid()),
            "the jar at {} was let go before the moved session's jar ran; {}",
            socket.display(),
            a.tail()
        );
    }
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let term = Terminal::attach(&world, &world.sessions()[0]);
    let waits = "thissessioncamefrom";
    let elsewhere = "isrunninginanotherspyc";
    eventually(
        "the moved session's spyc says whose its tabs' jars are",
        || {
            let shown = squeezed(&term.text());
            shown.contains(waits) || shown.contains(elsewhere)
        },
        || term.text(),
    );
    assert!(
        squeezed(&term.text()).contains(waits),
        "the moved session's spyc took the jars for another spyc's, not the one it took the \
         session from: {}",
        term.text()
    );
    // A tab of its own in beta, the project that stays, while the jar runs
    // and nothing is let go yet: the keys are dropped.
    let jars = world.jars().len();
    a.type_keys(b"\x01c\x15cat\r");
    let dropped = "keysareignored";
    eventually(
        "the detaching spyc drops the keys, or opens the tab",
        || squeezed(&a.text()).contains(dropped) || world.jars().len() > jars,
        || a.tail(),
    );
    assert!(
        squeezed(&a.text()).contains(dropped) && world.jars().len() == jars,
        "a key typed while the moved session's jar started reached the detaching spyc; {}",
        a.tail()
    );
    drop(gate);
    let moved: Vec<PathBuf> = world
        .saved()
        .into_iter()
        .find(|m| m.pid != Some(a.pid()))
        .map_or_default(|m| m.jars);
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session names alpha's jars"
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    kept_for(&world, &before, &moved, taker);
    drop(term);
    no_check_fired(&world, "after the detach");
}

/// #2037 with #1742's stop: `:detach project alpha` whose moved session's jar
/// holds its lock and never answers (held at `lock-taken`). Keys are held
/// while it starts, `^d` among them until the status line says the jar hasn't
/// answered, with `^d` as how to stop; `^d` then stops the wait. The stop
/// ends only that session's jar, by its pid, and lands as a failed start:
/// alpha stays, every jar still the detaching spyc's with the program it
/// held, and the moved session's file goes.
#[test]
fn a_slow_detach_is_stopped_by_ctrl_d_and_its_project_stays() {
    let _turn = Turn::take();
    let world = World::pausing_at("lock-taken");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (a, _) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(&world, &[(a.pid(), 2 * TABS)]);
    let _held = world.pause_fifo();
    // A `^d` typed as the start begins, before any note: dropped.
    a.type_keys(b":detach project alpha\r\x04");
    let mut name = String::new();
    eventually(
        "the moved session is saved",
        || {
            name = (world.saved().into_iter())
                .find(|m| m.pid.is_none())
                .map_or_default(|m| m.name);
            !name.is_empty()
        },
        || format!("{:?}", world.saved()),
    );
    let socket = world
        .runtime()
        .join("spyc/sessions")
        .join(format!("{name}.sock"));
    let mut jar = None;
    eventually(
        "the moved session's jar holds its lock at lock-taken",
        || {
            if let spyc_jar::lock::Holder::Held(pid) = spyc_jar::lock::holder(&socket) {
                jar = i32::try_from(pid).ok();
            }
            jar.is_some()
        },
        || a.tail(),
    );
    let jar = jar.unwrap();
    eventually(
        "the detaching spyc says the moved session's jar hasn't answered",
        || shows(&a, "no answer from"),
        || a.tail(),
    );
    assert!(
        shows(&a, "^d stops waiting"),
        "the detach didn't say ^d stops waiting, or a ^d before that stopped it; {}",
        a.tail()
    );
    a.type_keys(b"\x04");
    eventually(
        "the stopped detach lands",
        || shows(&a, "didn't start"),
        || a.tail(),
    );
    assert!(
        shows(&a, "stopped waiting for"),
        "the detach didn't say it stopped waiting; {}",
        a.tail()
    );
    eventually(
        "the moved session's jar ends",
        || !alive(jar),
        || format!("the moved session's jar {jar} runs on after the stop"),
    );
    for (socket, program) in &before.jars {
        if let Err(why) = program_held(socket, *program) {
            panic!("after the stopped detach: {why}");
        }
        assert_eq!(
            answered_owner(socket),
            Some(a.pid()),
            "the jar at {} isn't the detaching spyc's after the stop; {}",
            socket.display(),
            a.tail()
        );
    }
    eventually(
        "the moved session's file goes",
        || world.saved().iter().all(|m| m.name != name),
        || format!("{:?}", world.saved()),
    );
    no_check_fired(&world, "after the stopped detach");
}

/// Whether a row `spyc` shows says `words`, spaces aside: its draws since
/// it last took the screen, replayed onto a grid. A draw writes only the
/// cells that changed, so the stream of a line drawn over another lacks
/// the letters the two share at the same columns.
fn shows(spyc: &Spyc, words: &str) -> bool {
    let text = spyc.text();
    let Some(at) = text.rfind(ALT_SCREEN) else {
        return false;
    };
    let mut rows: Vec<Vec<char>> = Vec::new();
    let (mut row, mut col) = (0usize, 0usize);
    let mut chars = text[at + ALT_SCREEN.len()..].chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut last = None;
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            last = Some(c);
                            break;
                        }
                        params.push(c);
                    }
                    let n: Vec<usize> = (params.split(';'))
                        .map(|p| p.parse().unwrap_or(1).max(1))
                        .collect();
                    match last {
                        Some('H' | 'f') => {
                            row = n[0] - 1;
                            col = n.get(1).copied().unwrap_or(1) - 1;
                        }
                        Some('J') if params == "2" => rows.clear(),
                        Some('K') => {
                            if let Some(r) = rows.get_mut(row) {
                                r.truncate(col);
                            }
                        }
                        _ => {}
                    }
                }
                Some(']') => {
                    let mut esc = false;
                    for c in chars.by_ref() {
                        if c == '\x07' || (esc && c == '\\') {
                            break;
                        }
                        esc = c == '\x1b';
                    }
                }
                _ => {}
            },
            '\r' => col = 0,
            '\n' => row += 1,
            c if c.is_control() => {}
            c => {
                if rows.len() <= row {
                    rows.resize(row + 1, Vec::new());
                }
                let cells = &mut rows[row];
                if cells.len() <= col {
                    cells.resize(col + 1, ' ');
                }
                cells[col] = c;
                col += unicode_width::UnicodeWidthChar::width(c)
                    .unwrap_or(1)
                    .max(1);
            }
        }
    }
    let words: String = words.chars().filter(|c| !c.is_whitespace()).collect();
    rows.iter().any(|cells| {
        (cells.iter().filter(|c| !c.is_whitespace()))
            .collect::<String>()
            .contains(&words)
    })
}

/// How many keys a spyc dropped as read before its pop-up was drawn, by its
/// debug log.
fn keys_dropped(world: &World) -> usize {
    std::fs::read_dir(world.state().join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .map(|text| {
            text.lines()
                .filter(|l| l.contains("orphan jars: key dropped"))
                .count()
        })
        .sum()
}

/// #2037, #1965: a running spyc's session names jars no spyc owns.
/// `:detach project alpha` is killed at `move.released:2`, every moved jar let go,
/// while the spyc in the moved session's own jar is held at `app.new`. `spyc -r`
/// restores the killed spyc's session, a crash's, and takes every jar, alpha's too;
/// the moved session's spyc comes up with alpha's tabs held by the `-r` spyc, which
/// then ends as a crash would. Alpha's jars have no owner, named by the session of a
/// running spyc that says it doesn't hold them, and beta's are named only by
/// sessions whose spycs have gone. A new spyc offers all of them, and `r` there
/// takes the same programs back.
#[test]
fn jars_a_running_session_names_and_no_spyc_owns_are_offered() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let fault = "move.released:2";
    let mut a = Spyc::start(&world, spyc, (&home, &alpha), &[], Some(fault));
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    let before = running(&world, &[(a.pid(), 2 * TABS)]);
    let every: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let a_pid = a.pid();
    eventually(
        "premise: the first spyc's session names every jar",
        || {
            world
                .saved()
                .iter()
                .any(|m| m.pid == Some(a_pid) && every.iter().all(|j| m.jars.contains(j)))
        },
        || format!("{:?}", world.saved()),
    );
    a.type_keys(b":detach project alpha\r");
    let gate = hold(&go, "the moved session's spyc stands at app.new");
    a.killed_at(&world, fault);
    let saved = world.saved();
    let moved: Vec<PathBuf> = saved
        .iter()
        .find(|m| m.pid.is_none())
        .map_or_default(|m| m.jars.clone());
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session names alpha's jars: {saved:?}"
    );
    let given = saved.iter().find(|m| m.pid == Some(a_pid)).map_or_else(
        || panic!("premise: the killed spyc's session: {saved:?}"),
        |m| m.name.clone(),
    );
    let home = world.home("hd", 0);
    let d = Spyc::start_with(
        &world,
        spyc,
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PAUSE", "none-such")],
    );
    let mut number = None;
    eventually(
        &format!("the -r picker lists {given}"),
        || {
            number = picker_number(&d.text(), &given);
            number.is_some()
        },
        || d.tail(),
    );
    d.type_keys(&[number.unwrap()]);
    wait_owned(&world, &every, d.pid());
    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || d.tail(),
    );
    let s = answered_pid(&world.sessions()[0], "program_pid");
    let term = Terminal::attach(&world, &world.sessions()[0]);
    eventually(
        "the moved session's spyc draws its project",
        || squeezed(&term.text()).contains("alpha-files.txt"),
        || term.text(),
    );
    assert!(
        squeezed(&term.text()).contains("[1]"),
        "the moved session's spyc restored its own session without the tabs it was handed, \
         another spyc holding their jars: {}",
        term.text()
    );
    eventually(
        "the moved session's spyc saves its session",
        || world.saved().iter().any(|m| m.pid == Some(s)),
        || format!("{:?}", world.saved()),
    );
    let its = jars_saved_by(&world, s);
    assert!(
        moved.iter().all(|j| its.contains(j)),
        "the moved session's spyc restored its own session as a copy, which names none of the \
         jars it was handed, another spyc holding them: {its:?}"
    );
    eventually(
        "premise: the moved session's spyc says its tabs run for another spyc",
        || on_screen(&term.text()).contains("isrunninginanotherspyc"),
        || term.text(),
    );
    let d_pid = d.pid();
    let killed = std::process::Command::new(crate::fork_lock::tool("kill"))
        .arg("-9")
        .arg(d_pid.to_string())
        .fork_status()
        .unwrap();
    assert!(killed.success(), "kill -9 {d_pid}");
    // Reaped here: a killed child the test still holds reads as alive.
    drop(d);
    eventually("the -r spyc is gone", || !alive(d_pid), String::new);
    eventually(
        "premise: every jar has no owner, alpha's named by the session of a running spyc",
        || {
            every.iter().all(|j| ownerless(j))
                && world
                    .saved()
                    .iter()
                    .any(|m| m.pid == Some(s) && moved.iter().all(|j| m.jars.contains(j)))
        },
        || format!("{:?}", world.saved()),
    );
    let c = third_spyc(&world, "gamma", false);
    let said = its_look(&world, &c);
    assert_eq!(
        said,
        format!("{LOOKED}{}", 2 * TABS),
        "jars no spyc owns, alpha's named by a running spyc's session, weren't all offered; {}",
        c.tail()
    );
    eventually(
        "the third spyc draws its offer",
        || squeezed(&c.text()).contains("nospycowns"),
        || c.tail(),
    );
    let mut sent = 0;
    eventually(
        "r in the third spyc takes every jar back",
        || {
            if every
                .iter()
                .all(|j| pid_of(j, "owner_pid") == Some(c.pid()))
            {
                return true;
            }
            if sent == 0 || keys_dropped(&world) >= sent {
                c.type_keys(b"r");
                sent += 1;
            }
            false
        },
        || c.tail(),
    );
    nothing_lost(&world, &before, "r took the jars no spyc owned back");
    no_check_fired(&world, "after the -r spyc ended");
}

/// A `-r` spyc showing its picker with session `name` on it: that spyc,
/// the row the picker drew for the session, and its number.
fn spyc_r_row(world: &World, name: &str) -> (Spyc, String, u8) {
    spyc_r_row_in(world, name, "hd")
}

/// [`spyc_r_row`], the `-r` spyc's home `home`: a test may start two.
pub fn spyc_r_row_in(world: &World, name: &str, home: &str) -> (Spyc, String, u8) {
    let d = spyc_r(world, home);
    let (status, number) = judged_row(&d, name);
    (d, status, number)
}

/// A `-r` spyc, its home `home`.
fn spyc_r(world: &World, home: &str) -> Spyc {
    let home = world.home(home, 0);
    Spyc::start_with(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["-r"],
        &[("SPYC_PAUSE", "none-such")],
    )
}

/// Session `name`'s status and number in the `-r` spyc `d`'s picker once
/// its jars have answered: a row still `checking` is waited out.
pub fn judged_row(d: &Spyc, name: &str) -> (String, u8) {
    let mut judged = None;
    eventually(
        &format!("the -r picker lists {name}, its jars asked"),
        || {
            judged = judged_in(&d.text(), name);
            judged.is_some()
        },
        || d.tail(),
    );
    judged.expect("judged above")
}

/// What ends each frame spyc draws (DEC 2026).
pub const FRAME_END: &str = "\x1b[?2026l";

/// Session `name`'s status and number in `text`, what a `-r` spyc has
/// sent its terminal, once its jars have answered. Read from the frames
/// drawn to their end: what comes after may stop in the middle of a word.
fn judged_in(text: &str, name: &str) -> Option<(String, u8)> {
    let text = &text[..text.rfind(FRAME_END)?];
    let number = picker_number(text, name)?;
    let status = picker_status(text, name);
    (!status.starts_with("checking")).then_some((status, number))
}

/// A picker's row read while it is still being drawn says nothing of its
/// session, wherever the read cuts it: neither a `running` read as
/// `runnin` (#2504) nor a `checking` read as `checki` is an answer.
#[test]
fn a_row_still_being_drawn_is_not_judged() {
    let frame = |status: &str| {
        format!(
            "\x1b[?2026h\x1b[4;3H\x1b[39;49m│2 \x1b[4;12H[1]\x1b[4;17HNUTMEG_CORIANDER\x1b[4;40H{status}\
             \x1b[4;49Hjust now\x1b[4;64H/tmp/hfj5UbXc/alpha  [sh]\x1b[4;114H│\x1b[5;3H│3 \
             \x1b[5;12H[2]\x1b[5;17HFENUGREEK_CORIANDER\x1b[5;40H{status}\x1b[5;49Hjust now\
             \x1b[5;64H/tmp/hfj5UbXc/beta  [sh,sh]\x1b[5;114H│\x1b[?2026l"
        )
    };
    let drawn = frame("checking") + &frame("running");
    let misread: Vec<(usize, String)> = (0..=drawn.len())
        .filter(|&end| drawn.is_char_boundary(end))
        .filter_map(|end| {
            let (status, _) = judged_in(&drawn[..end], "FENUGREEK_CORIANDER")?;
            (!status.starts_with("running")).then_some((end, status))
        })
        .collect();
    assert!(
        misread.is_empty(),
        "a row was judged before it was drawn, at each of these lengths: {misread:?}"
    );
    let (status, number) = judged_in(&drawn, "FENUGREEK_CORIANDER").expect("both frames drawn");
    assert_eq!((status.starts_with("running"), number), (true, b'2'));
}

/// Pick row `number` in the `-r` spyc `d`'s picker, and wait for that spyc
/// to save what it restored.
pub fn spyc_r_picks(world: &World, d: &Spyc, number: u8) {
    d.type_keys(&[number]);
    eventually(
        "the -r spyc saves what it restored",
        || world.saved().iter().any(|m| m.pid == Some(d.pid())),
        || d.tail(),
    );
}

/// The jars the sessions spyc `pid` saved name as its tabs' that it
/// opened, or as its tasks': none it keeps saved, unopened.
fn jars_opened_by(world: &World, pid: i32) -> Vec<PathBuf> {
    world
        .saved()
        .into_iter()
        .filter(|m| m.pid == Some(pid))
        .flat_map(|m| m.opened)
        .collect()
}

/// #2356: a jar a record keeps with an unopened tab, and that a tab it opened
/// has too, counts as opened.
#[test]
fn a_jar_kept_unopened_and_opened_too_counts_as_opened() {
    let record = serde_json::json!({
        "name": "S", "pid": 1, "epoch_secs": 1,
        "projects": [{"tabs": [
            {"jar_socket": "/both", "unopened": true},
            {"jar_socket": "/both"},
            {"jar_socket": "/kept", "unopened": true},
        ]}],
        "tasks": [{"jar_socket": "/task"}],
    });
    let saved = Saved::parse(&record).expect("premise: a record");
    let opened: Vec<PathBuf> = ["/both", "/task"].map(PathBuf::from).into();
    assert_eq!(saved.opened, opened);
}

/// The jars of the tabs the sessions spyc `pid` saved keep, unopened.
pub fn jars_kept_unopened_by(world: &World, pid: i32) -> Vec<PathBuf> {
    world
        .saved()
        .into_iter()
        .filter(|m| m.pid == Some(pid))
        .flat_map(|m| m.unopened)
        .collect()
}

/// The jars the sessions spyc `pid` saved name.
fn jars_saved_by(world: &World, pid: i32) -> Vec<PathBuf> {
    world
        .saved()
        .into_iter()
        .filter(|m| m.pid == Some(pid))
        .flat_map(|m| m.jars)
        .collect()
}

/// #2037: `spyc -r` while `:detach project alpha` stands on its worker at
/// `move.jar-starting`, the moved session saved as no running spyc's and its
/// jar not started, every moved jar still the detaching spyc's. The picker
/// marks the session `running` and restores only a copy, which names none of
/// its jars; let go on, the moved session's own spyc takes every one.
#[test]
fn spyc_r_before_the_moved_sessions_jar_starts_restores_only_a_copy() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("move.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, mut jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    jars += TABS;
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b":detach project alpha\r");
    let gate = hold(
        &go,
        "the detaching spyc's worker stands before the jar starts",
    );
    let moved_session = world
        .saved()
        .into_iter()
        .find(|m| m.pid != Some(a.pid()))
        .unwrap_or_else(|| panic!("premise: the moved session saved: {:?}", world.saved()));
    let moved = moved_session.jars.clone();
    assert!(world.sessions().is_empty(), "premise: no session jar yet");
    for s in &moved {
        assert_eq!(
            answered_owner(s),
            Some(a.pid()),
            "premise: the detaching spyc owns {}",
            s.display()
        );
    }
    let (d, status, number) = spyc_r_row(&world, &moved_session.name);
    assert!(
        status.starts_with("running"),
        "the -r picker offered {}, before its jar started, as no spyc's: {status:?}",
        moved_session.name
    );
    spyc_r_picks(&world, &d, number);
    let its = jars_saved_by(&world, d.pid());
    assert!(
        !moved.iter().any(|j| its.contains(j)),
        "the -r spyc's session names the moved jars: {its:?}"
    );
    drop(gate);
    eventually(
        "the moved session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    a.wait_drawn("runs on as session");
    let owners = || moved.iter().map(|s| answered_owner(s)).collect::<Vec<_>>();
    eventually(
        "the moved session's own spyc takes every moved jar",
        || moved.iter().all(|s| answered_owner(s) == Some(taker)),
        || {
            format!(
                "owners {:?}; taker {taker}, -r spyc {}, giver {}; saved {:?}; -r spyc: {}",
                owners(),
                d.pid(),
                a.pid(),
                world.saved(),
                d.tail()
            )
        },
    );
    kept_for(&world, &before, &moved, taker);
}

/// #2037, in `^d`: `spyc -r` while its worker stands at
/// `detach.jar-starting`, the session saved as no running spyc's and its jar
/// not started. The picker marks it `running`, and the session's own spyc
/// takes every jar.
#[test]
fn spyc_r_before_a_ctrl_d_jar_starts_restores_only_a_copy() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("detach.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04\x04");
    let gate = hold(&go, "the ^d worker stands before the jar starts");
    let name = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: saved as no running spyc's: {:?}", world.saved()))
        .name;
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    assert!(world.sessions().is_empty(), "premise: no session jar yet");
    let (d, status, number) = spyc_r_row(&world, &name);
    assert!(
        status.starts_with("running"),
        "the -r picker offered {name}, before its ^d's jar started, as no spyc's: {status:?}"
    );
    spyc_r_picks(&world, &d, number);
    let its = jars_saved_by(&world, d.pid());
    assert!(
        !jars.iter().any(|j| its.contains(j)),
        "the -r spyc's session names the session's jars: {its:?}"
    );
    drop(gate);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        String::new,
    );
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    let owners = || jars.iter().map(|s| answered_owner(s)).collect::<Vec<_>>();
    eventually(
        "the session's own spyc takes every jar",
        || jars.iter().all(|s| answered_owner(s) == Some(taker)),
        || {
            format!(
                "owners {:?}; taker {taker}, -r spyc {}; saved {:?}; -r spyc: {}",
                owners(),
                d.pid(),
                world.saved(),
                d.tail()
            )
        },
    );
}

/// #2037: `:detach project alpha` killed at `point`, after the moved
/// session's jar runs and before the detaching spyc saved its session without
/// alpha. The moved session's spyc takes alpha's jars, and `spyc -r` of the
/// killed spyc's session takes beta's and never brings alpha back a second
/// time: its session names no jar of alpha's.
fn the_giver_restored_after(point: &'static str) {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let case = Case {
        handover: Handover::DetachProject,
        point,
        back: Back::Attach,
        runs: Runs::Tabs,
    };
    let (before, _alive) = crash_move(&world, &case);
    let back = bring_back(&world, &before, Back::Attach);
    nothing_lost(&world, &before, &format!("back after {point}"));
    let s = answered_pid(&world.sessions()[0], "program_pid");
    let moved: Vec<PathBuf> = before
        .jars
        .keys()
        .filter(|j| answered_owner(j) == Some(s))
        .cloned()
        .collect();
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session's spyc owns alpha's jars"
    );
    for r in &back {
        let its = jars_saved_by(&world, r.pid());
        let twice: Vec<&PathBuf> = moved.iter().filter(|j| its.contains(j)).collect();
        assert!(
            twice.is_empty(),
            "spyc -r of the killed spyc's session brings alpha back beside the moved \
             session's spyc, naming {twice:?}; {}",
            r.tail()
        );
    }
}

#[test]
fn the_giver_restored_after_move_first_released_brings_alpha_back_once() {
    the_giver_restored_after("move.released:1");
}

#[test]
fn the_giver_restored_after_move_jar_started_brings_alpha_back_once() {
    the_giver_restored_after("move.jar-started");
}

/// #2037: the detaching spyc's own session, saved as it lets the project go,
/// names none of the moved jars, read while it stands at `move.resaved`,
/// before any later save could make up for one held back.
#[test]
fn a_detach_saves_its_session_without_the_moved_jars_as_it_lets_them_go() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("move.resaved");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (a, mut jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    jars += TABS;
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b":detach project alpha\r");
    let gate = hold(&go, "the detaching spyc stands at move.resaved");
    let saved = world.saved();
    let moved: Vec<PathBuf> = saved
        .iter()
        .find(|m| m.pid != Some(a.pid()))
        .map_or_default(|m| m.jars.clone());
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session names alpha's jars: {saved:?}"
    );
    let own = jars_saved_by(&world, a.pid());
    let named: Vec<&PathBuf> = moved.iter().filter(|j| own.contains(j)).collect();
    assert!(
        named.is_empty(),
        "the detaching spyc's session, saved as it let alpha go, still names {named:?}: {own:?}"
    );
    assert_eq!(own.len(), TABS, "premise: it names beta's jars: {saved:?}");
    drop(gate);
    a.wait_drawn("runs on as session");
    let taker = answered_pid(&world.sessions()[0], "program_pid");
    kept_for(&world, &before, &moved, taker);
}

/// Jars stopped (`SIGSTOP`) for as long as this lives, then let on: a jar
/// that doesn't answer in time.
pub struct Stopped(Vec<i32>);

impl Stopped {
    pub fn pids(pids: Vec<i32>) -> Self {
        for &p in &pids {
            signal(p, rustix::process::Signal::STOP);
        }
        Self(pids)
    }

    pub fn jars(jars: &[PathBuf]) -> Self {
        Self::pids(jars.iter().map(|j| answered_pid(j, "pid")).collect())
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        for &p in &self.0 {
            signal(p, rustix::process::Signal::CONT);
        }
    }
}

pub fn signal(pid: i32, s: rustix::process::Signal) {
    let _ = rustix::process::kill_process(rustix::process::Pid::from_raw(pid).unwrap(), s);
}

/// A `^d`'d session saved as no running spyc's, its spyc killed at
/// `detach.jar-starting`: every jar with no owner, no session jar. The
/// world, the session's name and its jars.
fn dead_detach() -> (World, String, Vec<PathBuf>) {
    let (world, go) = World::pausing_spyc_at("detach.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let _before = running(&world, &[(a.pid(), n)]);
    a.type_keys(b"\x04\x04");
    let gate = hold(&go, "the ^d worker stands before the jar starts");
    let saved = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: saved as no running spyc's: {:?}", world.saved()));
    signal(a.pid(), rustix::process::Signal::KILL);
    let _ = a.exit();
    drop(gate);
    let jars = saved.jars.clone();
    eventually(
        "premise: every jar of the session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    assert!(world.sessions().is_empty(), "premise: no session jar");
    (world, saved.name, jars)
}

/// The `-r` spyc's picker, while `stopped` jars of session `name` don't
/// answer: no jar is asked on spyc's loop (#2037), so the row is drawn
/// saying it is being checked, and the pick is answered at once, saying it
/// waits for the jars, before anything is restored. A loop that asked them
/// itself would draw the row only once they had answered or timed out, and
/// restore at the pick with nothing said first. The `-r` spyc.
fn no_frame_held_back(world: &World, name: &str, stopped: &[PathBuf]) -> Spyc {
    let stopped = Stopped::jars(stopped);
    let d = spyc_r(world, "hd");
    let mut number = None;
    eventually(
        &format!("the -r picker lists {name}"),
        || {
            number = picker_number(&d.text(), name);
            number.is_some()
        },
        || d.tail(),
    );
    let status = picker_status(&d.text(), name);
    assert!(
        status.starts_with("checking"),
        "the -r picker's row for {name}, a jar of it not answering, was drawn only once its \
         jars had been asked on spyc's loop: {status:?}"
    );
    let drawn = d.text().len();
    d.type_keys(&[number.expect("listed above")]);
    let said = |d: &Spyc| {
        let text = d.text();
        let after = squeezed(text.get(drawn..).unwrap_or_default());
        (after.contains("checking"), after.contains("restored"))
    };
    eventually(
        "the -r spyc answers the pick",
        || {
            let (checking, restored) = said(&d);
            checking || restored
        },
        || d.tail(),
    );
    let (checking, restored) = said(&d);
    drop(stopped);
    assert!(
        checking && !restored,
        "the pick of {name}, a jar of it not answering, was restored on spyc's loop with \
         nothing said first: {}",
        d.tail()
    );
    d
}

/// #2037: one of a dead `^d`'s two jars stopped.
#[test]
fn a_stopped_jar_holds_no_frame_back() {
    let _turn = Turn::take();
    let (world, name, jars) = dead_detach();
    no_frame_held_back(&world, &name, &jars[..1]);
}

/// #2037: both of a dead `^d`'s jars stopped.
#[test]
fn two_stopped_jars_hold_no_frame_back() {
    let _turn = Turn::take();
    let (world, name, jars) = dead_detach();
    no_frame_held_back(&world, &name, &jars);
}

/// #2037: a `^d` held at `detach.jar-starting`, its giver alive and owning
/// every jar, the first stopped. Picked, the session is restored as a copy
/// once its jars have answered.
#[test]
fn a_stopped_jar_of_a_live_givers_session_holds_no_frame_back() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("detach.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let _before = running(&world, &[(a.pid(), n)]);
    a.type_keys(b"\x04\x04");
    let gate = hold(&go, "the ^d worker stands before the jar starts");
    let saved = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: saved as no running spyc's: {:?}", world.saved()));
    let d = no_frame_held_back(&world, &saved.name, &saved.jars[..1]);
    eventually(
        "the -r spyc says it restored a copy",
        || squeezed(&d.text()).contains("restoredacopy"),
        || d.tail(),
    );
    drop(gate);
}

/// #2037: `:detach project alpha` killed at `move.jar-started`, the moved
/// session's spyc owning alpha's jars, one of them stopped while `spyc -r`
/// restores the killed spyc's session. The jar that doesn't answer is left
/// alone: the restore doesn't take it, and the picker says it didn't answer.
#[test]
fn a_moved_jar_that_doesnt_answer_is_left_to_its_owner() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let case = Case {
        handover: Handover::DetachProject,
        point: "move.jar-started",
        back: Back::Attach,
        runs: Runs::Tabs,
    };
    let (before, _alive) = crash_move(&world, &case);
    let s = attach_back(&world, "alpha-files.txt", &before);
    let moved: Vec<PathBuf> = before
        .jars
        .keys()
        .filter(|j| answered_owner(j) == Some(s))
        .cloned()
        .collect();
    assert_eq!(
        moved.len(),
        TABS,
        "premise: the moved session's spyc owns alpha's jars"
    );
    let giver = world
        .saved()
        .into_iter()
        .filter(|m| m.pid.is_some() && !m.running())
        .max_by_key(|m| m.epoch)
        .unwrap_or_else(|| panic!("premise: the killed spyc's session: {:?}", world.saved()));
    assert!(
        moved.iter().all(|j| giver.jars.contains(j)),
        "premise: the killed spyc's session names alpha's jars: {giver:?}"
    );
    let stopped = Stopped::jars(&moved[..1]);
    let (d, status, number) = spyc_r_row(&world, &giver.name);
    spyc_r_picks(&world, &d, number);
    drop(stopped);
    std::thread::sleep(Duration::from_secs(3));
    let its = jars_opened_by(&world, d.pid());
    let twice: Vec<&PathBuf> = moved.iter().filter(|j| its.contains(j)).collect();
    assert!(
        twice.is_empty(),
        "spyc -r of the killed spyc's session took {twice:?}, which the moved session's spyc {s} \
         owns, its jar slow to answer; {}",
        d.tail()
    );
    assert!(
        status.starts_with("noanswer"),
        "the -r picker's row for {}, a jar of it not answering, doesn't say so: {status:?}",
        giver.name
    );
}

/// #2037: `:detach project alpha` killed at `move.jar-starting`, so the moved
/// session is saved as no running spyc's with no session jar, and the killed
/// spyc's own file still names alpha. `spyc -r` of that file takes all four
/// jars. A second `spyc -r` of the moved session, which no spyc runs, doesn't
/// mark it `running`, and starts none of alpha's programs again.
#[test]
fn a_dead_detachers_moved_session_is_not_held_by_the_restore_of_its_file() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("move.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, mut jars) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let beta = world.project("beta");
    a.type_keys(b" n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    jars += TABS;
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b":detach project alpha\r");
    let gate = hold(
        &go,
        "the detaching spyc's worker stands before the jar starts",
    );
    let a_pid = a.pid();
    let moved = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: the moved session saved: {:?}", world.saved()));
    let giver = world
        .saved()
        .into_iter()
        .find(|m| m.pid == Some(a_pid))
        .unwrap_or_else(|| panic!("premise: the giver's session saved: {:?}", world.saved()));
    assert!(
        moved.jars.iter().all(|j| giver.jars.contains(j)),
        "premise: the giver's file still names alpha: {:?}",
        world.saved()
    );
    signal(a_pid, rustix::process::Signal::KILL);
    let _ = a.exit();
    drop(gate);
    let every: Vec<PathBuf> = before.jars.keys().cloned().collect();
    eventually(
        "premise: every jar has no owner",
        || every.iter().all(|j| ownerless(j)),
        String::new,
    );
    assert!(world.sessions().is_empty(), "premise: no session jar");
    let (r, _giver_row, giver_number) = spyc_r_row(&world, &giver.name);
    spyc_r_picks(&world, &r, giver_number);
    wait_owned(&world, &every, r.pid());
    let tab_jars = world.jars().len();
    let (e, moved_row, moved_number) = spyc_r_row_in(&world, &moved.name, "he");
    assert!(
        !moved_row.starts_with("running"),
        "{}, saved by a spyc that died before its jar started, was marked running in the -r \
         picker while the spyc that restored its giver's file owns its jars: {moved_row:?}",
        moved.name
    );
    e.type_keys(&[moved_number]);
    eventually(
        "the second -r spyc says what it restored",
        || squeezed(&e.text()).contains("restored"),
        || e.tail(),
    );
    std::thread::sleep(Duration::from_secs(3));
    let shown = squeezed(&e.text());
    let at = shown.rfind("restored").unwrap_or(0);
    let flash: String = shown[at..].chars().take(160).collect();
    assert_eq!(
        world.jars().len(),
        tab_jars,
        "spyc -r of {} started programs another spyc runs; it said {flash:?}",
        moved.name
    );
}

/// #2037: a dead `^d`'s session, one of its jars owned by a live process that
/// is no spyc on its way to the session (the test, as a spyc would be).
/// `spyc -r` says only what is true of it: no session jar runs, so not that
/// its own jar's spyc is taking it.
#[test]
fn a_restore_of_a_session_a_live_process_holds_a_jar_of_says_only_whats_true() {
    let _turn = Turn::take();
    let (world, name, jars) = dead_detach();
    let stem = jars[0].file_stem().unwrap();
    let token =
        spyc_jar::client::read_token_file(&world.state().join("spyc/jar-tokens").join(stem))
            .unwrap();
    let (owner, _) = connect_jar(&jars[0], Role::Owner, &token);
    let pinging = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let pinger = {
        let pinging = Arc::clone(&pinging);
        std::thread::spawn(move || {
            let mut n = 0;
            while pinging.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                let _ = owner.send(&Msg::Ping { n });
                std::thread::sleep(Duration::from_millis(500));
            }
            drop(owner);
        })
    };
    let me = i32::try_from(std::process::id()).unwrap();
    eventually(
        "the test owns the first jar",
        || answered_owner(&jars[0]) == Some(me),
        String::new,
    );
    let (d, _status, number) = spyc_r_row(&world, &name);
    d.type_keys(&[number]);
    eventually(
        "the -r spyc says what it restored",
        || squeezed(&d.text()).contains("restored"),
        || d.tail(),
    );
    std::thread::sleep(Duration::from_secs(2));
    let shown = squeezed(&d.text());
    let at = shown.rfind("restored").unwrap_or(0);
    let flash: String = shown[at.saturating_sub(40)..].chars().take(200).collect();
    pinging.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = pinger.join();
    assert!(
        !(flash.contains("itsownjar'sspycistaking") && world.sessions().is_empty()),
        "-r said {name}'s own jar's spyc is taking it, but no session jar runs: {flash:?}"
    );
}

/// #2037: a dead `^d`'s session, one of its two jars owned by a live process.
/// The `-r` picker marks it `running`: any jar owned elsewhere holds it, not
/// only every one.
#[test]
fn one_jar_owned_elsewhere_marks_the_session_running() {
    let _turn = Turn::take();
    let (world, name, jars) = dead_detach();
    let stem = jars[0].file_stem().unwrap();
    let token =
        spyc_jar::client::read_token_file(&world.state().join("spyc/jar-tokens").join(stem))
            .unwrap();
    let (owner, _) = connect_jar(&jars[0], Role::Owner, &token);
    let me = i32::try_from(std::process::id()).unwrap();
    eventually(
        "the test owns the first jar",
        || answered_owner(&jars[0]) == Some(me),
        String::new,
    );
    let (_d, status, _number) = spyc_r_row(&world, &name);
    drop(owner);
    assert!(
        status.starts_with("running"),
        "a session one of whose jars a live process owns was offered as no spyc's: {status:?}"
    );
}

/// #2037: a `^d`'d session whose own session jar was killed (its socket and
/// lock file left, the lock free) before its spyc took anything, its giver
/// gone. No spyc has it: the picker doesn't mark it `running`, and `-r` takes
/// it whole.
#[test]
fn a_killed_session_jar_holds_no_session() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("app.new");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", TABS);
    let alpha = world.project("alpha");
    let mut a = Spyc::start(&world, spyc, (&home, &alpha), &[], None);
    drop(hold(&go, "the first spyc stands at app.new"));
    a.wait_drawn("alpha-files.txt");
    let _before = running(&world, &[(a.pid(), TABS)]);
    a.type_keys(b"\x04\x04");
    let gate = hold(&go, "the session's own spyc stands at app.new");
    let saved = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: saved as no running spyc's: {:?}", world.saved()));
    eventually(
        "premise: the session jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let jar = answered_pid(&socket, "pid");
    let program = answered_pid(&socket, "program_pid");
    // The first spyc takes the jar for started only once its welcome lands,
    // which can come after the session's spyc reaches its pause: a jar
    // killed before that is a start that failed, and the first spyc stays
    // (#2246). It has handed the session over once it exits.
    let _ = a.exit();
    signal(jar, rustix::process::Signal::KILL);
    signal(program, rustix::process::Signal::KILL);
    drop(gate);
    eventually(
        "premise: the killed session jar's lock is free, its socket left",
        || spyc_jar::lock::state(&socket) == spyc_jar::lock::LockState::Free && socket.exists(),
        String::new,
    );
    eventually(
        "premise: every jar has no owner",
        || saved.jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let (d, status, number) = spyc_r_row(&world, &saved.name);
    assert!(
        !status.starts_with("running"),
        "a session whose own jar was killed, its lock free, was marked running: {status:?}"
    );
    spyc_r_picks(&world, &d, number);
    let its = jars_saved_by(&world, d.pid());
    assert!(
        saved.jars.iter().all(|j| its.contains(j)),
        "-r of a session whose own jar was killed took {its:?} of {:?}",
        saved.jars
    );
}

/// #2037: a plain spyc in alpha with its two tabs, saved, then killed, so its
/// session file names its pid and every jar has no owner. The world, that
/// session's name and its jars.
pub fn crashed_plain() -> (World, String, Vec<PathBuf>) {
    crashed_plain_in(World::new(), |_, _| ())
}

/// [`crashed_plain`] in `world`, `started` run once its spyc has drawn.
pub fn crashed_plain_in(
    world: World,
    started: impl FnOnce(&World, &Spyc),
) -> (World, String, Vec<PathBuf>) {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    started(&world, &a);
    let _before = running(&world, &[(a.pid(), n)]);
    let saved = world
        .saved()
        .into_iter()
        .find(|m| m.pid == Some(a.pid()) && m.jars.len() == TABS)
        .unwrap_or_else(|| panic!("premise: a's session names its jars: {:?}", world.saved()));
    signal(a.pid(), rustix::process::Signal::KILL);
    let _ = a.exit();
    let jars = saved.jars.clone();
    eventually(
        "premise: every jar of the crashed session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    (world, saved.name, jars)
}

/// [`crashed_plain`], its spyc with a background task too: that task's jar
/// is the first of the jars.
pub fn crashed_with_a_task() -> (World, String, Vec<PathBuf>) {
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Task, None);
    let _before = running(&world, &[(a.pid(), n)]);
    let mut saved = None;
    eventually(
        "premise: a's session names its tabs' jars and its task's",
        || {
            saved = (world.saved().into_iter()).find(|m| {
                m.pid == Some(a.pid()) && m.tabs.len() == TABS && m.jars.len() == TABS + 1
            });
            saved.is_some()
        },
        || format!("{:?}; {}", world.saved(), a.tail()),
    );
    let saved = saved.expect("just found");
    signal(a.pid(), rustix::process::Signal::KILL);
    let _ = a.exit();
    let (tabs, mut jars): (Vec<PathBuf>, Vec<PathBuf>) =
        (saved.jars.into_iter()).partition(|j| saved.tabs.contains(j));
    assert_eq!(jars.len(), 1, "premise: one task's jar: {jars:?}");
    jars.extend(tabs);
    eventually(
        "premise: every jar of the crashed session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    (world, saved.name, jars)
}

/// #2523: a tab whose start outlasts the autosave's wait is saved with its
/// jar and no program, until the next autosave names it. A crash that
/// [`crashed_plain`] makes leaves a save that names every tab's program,
/// however late a tab lands, as every test that reads that save takes for
/// granted.
#[test]
fn a_crashed_spycs_save_names_every_program_however_late_a_tab_lands() {
    let _turn = Turn::take();
    let (world, landing) = World::pausing_spyc_at("tab.jar-started");
    let (world, name, _) = crashed_plain_in(world, |world, a| {
        let gate = hold(&landing, "a tab's start stands on its worker");
        eventually(
            "premise: a save names every jar, one tab still starting",
            || (world.saved().iter()).any(|m| m.jars.len() == TABS && !m.unnamed.is_empty()),
            || format!("{:?}; {}", world.saved(), a.tail()),
        );
        drop(gate);
    });
    let left = (world.saved().into_iter()).find(|m| m.name == name);
    assert!(
        left.as_ref().is_some_and(|m| m.unnamed.is_empty()),
        "the crash left a save that names no program for a tab: {left:?}"
    );
}

/// #2037: a crashed spyc's session, the jar of its first tab killed (SIGKILL)
/// and its socket left; with `lock_gone` its lock file is gone too, as a
/// cleaner of `$TMPDIR` deletes it, so nothing says the jar is dead and it
/// doesn't answer. `spyc -r` picks the session. Its file keeps the tab: with
/// the lock file, the jar is known dead, its tab starts again, and the file,
/// the restoring spyc's now, has both; without it, the tab is left alone, its
/// jar neither taken nor started again, and the file keeps that tab alone for
/// a later restore, as the restore says.
fn a_dead_jars_tab_is_kept(lock_gone: bool) {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let jar = answered_pid(&jars[0], "pid");
    let program = answered_pid(&jars[0], "program_pid");
    signal(jar, rustix::process::Signal::KILL);
    eventually(
        "premise: the killed jar is gone",
        || !alive(jar),
        String::new,
    );
    signal(program, rustix::process::Signal::KILL);
    assert!(
        jars[0].symlink_metadata().is_ok(),
        "premise: the killed jar's socket is left"
    );
    if lock_gone {
        std::fs::remove_file(spyc_jar::lock::path(&jars[0])).expect("premise: its lock file");
    }
    let (d, status, number) = spyc_r_row(&world, &name);
    spyc_r_picks(&world, &d, number);
    let files = || -> Vec<Saved> {
        (world.saved().into_iter())
            .filter(|m| m.name == name)
            .collect()
    };
    let keeps_it = |m: &Saved| {
        if lock_gone {
            m.held == 1 && m.jars == jars[..1]
        } else {
            m.held == TABS
        }
    };
    // Waited for: the file loses the other tab only after the save that
    // ends the pick's wait.
    eventually(
        &format!(
            "spyc -r of {name}, the jar of its first tab dead{}, leaves the session's file \
             with that tab, and with the other only if the file is its own",
            if lock_gone {
                " and its lock file gone"
            } else {
                ""
            }
        ),
        || matches!(&files()[..], [m] if keeps_it(m)),
        || format!("{:?}; row {status:?}; {}", files(), d.tail()),
    );
    if lock_gone {
        eventually(
            "spyc -r saves its own session",
            || world.saved().iter().any(|m| m.pid == Some(d.pid())),
            || d.tail(),
        );
        let unopened = jars_kept_unopened_by(&world, d.pid());
        assert!(
            unopened.contains(&jars[0]),
            "spyc -r's own save doesn't keep the tab whose jar didn't answer, unopened, for the \
             later restore it says it kept it for (#2325): {unopened:?}"
        );
        let its = jars_opened_by(&world, d.pid());
        assert!(
            !its.contains(&jars[0]),
            "spyc -r took or started again {}, a jar that didn't answer: {its:?}",
            jars[0].display()
        );
        eventually(
            "spyc -r says the tab whose jar didn't answer is kept for a later restore",
            || squeezed(&d.text()).contains("didn'tanswer,keptsavedforalaterrestore"),
            || d.tail(),
        );
    }
}

#[test]
fn a_dead_jar_whose_lock_file_is_gone_keeps_its_tab_for_a_later_restore() {
    a_dead_jars_tab_is_kept(true);
}

#[test]
fn a_dead_jar_whose_lock_file_is_left_has_its_tab_restored() {
    a_dead_jars_tab_is_kept(false);
}

/// #2037: `:detach tab 1` held before its session's jar starts. The giver's
/// own file still names the tab's jar, so only its handover lock tells
/// `spyc -r` the session is being handed over.
#[test]
fn spyc_r_before_a_detached_tabs_jar_starts_restores_only_a_copy() {
    spyc_r_mid_move_restores_only_a_copy(b":detach tab 1\r", "move.jar-starting", false);
}

/// Make the record of session `name` read as saved on another process table
/// (another boot and machine, as #1848's tests write it), its last save an
/// hour earlier, so a later save shows. Its path and that save's time.
pub fn made_elsewhere(world: &World, name: &str) -> (PathBuf, u64) {
    let dir = world.state().join("spyc/sessions");
    let path = std::fs::read_dir(&dir)
        .expect("premise: the sessions directory")
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|x| x == "json")
                && std::fs::read_to_string(p)
                    .ok()
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                    .is_some_and(|v| v.get("name").and_then(|n| n.as_str()) == Some(name))
        })
        .expect("premise: the session's record");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read the record")).expect("json");
    let o = json.as_object_mut().expect("an object");
    assert!(
        o.contains_key("process_boot"),
        "premise: the record says where it ran: {:?}",
        o.keys().collect::<Vec<_>>()
    );
    let epoch = o
        .get("epoch_secs")
        .and_then(serde_json::Value::as_u64)
        .expect("premise: the record says when it was saved")
        - 3600;
    o.insert("epoch_secs".into(), epoch.into());
    o.insert(
        "process_boot".into(),
        "6f1c2a10-2037-4000-8000-000000002037".into(),
    );
    o.insert("process_place".into(), "elsewhere-2037-place".into());
    o.insert("process_host".into(), "elsewhere-2037".into());
    std::fs::write(&path, serde_json::to_vec_pretty(&json).expect("json"))
        .expect("write the record");
    (path, epoch)
}

/// The `-r` spyc `d`'s picker row number for session `name`, once listed.
pub fn listed(d: &Spyc, name: &str) -> u8 {
    let mut number = None;
    eventually(
        &format!("the -r picker lists {name}"),
        || {
            number = picker_number(&d.text(), name);
            number.is_some()
        },
        || d.tail(),
    );
    number.expect("listed above")
}

/// #2037 at #1848's take-over: a crashed spyc's session, made to read as
/// saved on another table, the jar of its first tab stopped. `spyc -r`
/// asks, `t` takes it over: the stopped jar is left alone and the record
/// keeps its tab and no other, and the rest are taken. The taker crashes; a
/// later `spyc -r` of the record, the jar answering, takes it back, its
/// program the one that ran, and one of the taker's own session the rest.
#[test]
fn a_take_over_leaves_a_stopped_jar_to_a_later_restore() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let program = answered_pid(&jars[0], "program_pid");
    let jar0 = answered_pid(&jars[0], "pid");
    let (path, _) = made_elsewhere(&world, &name);
    let stopped = Stopped::jars(&jars[..1]);
    let d = spyc_r(&world, "hd");
    let number = listed(&d, &name);
    let asked = d.text().len();
    let after = |d: &Spyc, from: usize| squeezed(d.text().get(from..).unwrap_or_default());
    d.type_keys(&[number, b't']);
    eventually(
        "the take-over says what it restored",
        || after(&d, asked).contains("restored"),
        || d.tail(),
    );
    let said = after(&d, asked);
    let kept = Saved::parse(
        &serde_json::from_slice(&std::fs::read(&path).expect("the record is kept")).expect("json"),
    )
    .expect("a record");
    for j in &jars[1..] {
        eventually(
            "the take-over takes the answering jar",
            || answered_owner(j) == Some(d.pid()),
            || d.tail(),
        );
    }
    drop(stopped);
    eventually(
        "the stopped jar answers again",
        || described(&jars[0], "pid").is_some(),
        String::new,
    );
    let owner = answered_owner(&jars[0]);
    assert!(
        kept.jars == jars[..1] && kept.held == 1,
        "the take-over left more or less in the record than the jar that didn't answer: {kept:?}; {said}"
    );
    assert!(
        owner != Some(d.pid()),
        "the take-over took {}, which didn't answer; {said}",
        jars[0].display()
    );
    assert!(
        said.contains("didn'tanswer"),
        "the take-over doesn't say a jar didn't answer: {said}"
    );
    let status = each_session_takes_back_its_own(&world, d, &name, &jars);
    assert_eq!(
        (
            answered_pid(&jars[0], "pid"),
            answered_pid(&jars[0], "program_pid")
        ),
        (jar0, program),
        "the stopped jar's program didn't come back as it ran; row {status:?}"
    );
}

/// Spyc `d` restored a part of session `name`, leaving the first of its
/// `jars`, which didn't answer, and crashes. A `spyc -r` of `name` takes that
/// jar back, and one of `d`'s own session the rest, the first left to the
/// spyc that has it: how `name`'s row read in the picker.
pub fn each_session_takes_back_its_own(
    world: &World,
    mut d: Spyc,
    name: &str,
    jars: &[PathBuf],
) -> String {
    let own = (world.saved().into_iter())
        .find(|m| m.pid == Some(d.pid()) && m.name != name)
        .expect("premise: the restoring spyc saved its own session");
    signal(d.pid(), rustix::process::Signal::KILL);
    let _ = d.exit();
    eventually(
        "every jar of the session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let (e, status, number) = spyc_r_row_in(world, name, "he");
    spyc_r_picks(world, &e, number);
    eventually(
        "the later restore takes the jar the first left back",
        || answered_owner(&jars[0]) == Some(e.pid()),
        || e.tail(),
    );
    let (f, _, number) = spyc_r_row_in(world, &own.name, "hf");
    spyc_r_picks(world, &f, number);
    eventually(
        "a restore of the first restore's session takes the rest back",
        || (jars[1..].iter()).all(|j| answered_owner(j) == Some(f.pid())),
        || f.tail(),
    );
    assert_eq!(
        answered_owner(&jars[0]),
        Some(e.pid()),
        "the second took the first's jar"
    );
    status
}

/// #2037 at #1848's take-over: a crashed spyc's session, made to read as
/// saved on another table, its first jar owned by a live process here (the
/// test, as a spyc would be). `t` takes it over: that jar stays its
/// owner's, and the record keeps its tab through the taker's next save, as
/// it keeps every tab whose jar may still run.
#[test]
fn a_take_over_keeps_the_tab_of_a_jar_a_live_process_holds() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let stem = jars[0].file_stem().unwrap();
    let token =
        spyc_jar::client::read_token_file(&world.state().join("spyc/jar-tokens").join(stem))
            .unwrap();
    let (owner, _) = connect_jar(&jars[0], Role::Owner, &token);
    let pinging = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let pinger = {
        let pinging = Arc::clone(&pinging);
        std::thread::spawn(move || {
            let mut n = 0;
            while pinging.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                let _ = owner.send(&Msg::Ping { n });
                std::thread::sleep(Duration::from_millis(500));
            }
            drop(owner);
        })
    };
    let me = i32::try_from(std::process::id()).unwrap();
    eventually(
        "the test owns the first jar",
        || answered_owner(&jars[0]) == Some(me),
        String::new,
    );
    let (path, epoch) = made_elsewhere(&world, &name);
    let d = spyc_r(&world, "hd");
    let number = listed(&d, &name);
    d.type_keys(&[number, b't']);
    eventually(
        "the take-over takes the jar no one owns",
        || answered_owner(&jars[1]) == Some(d.pid()),
        || d.tail(),
    );
    let record = || {
        Saved::parse(
            &serde_json::from_slice(&std::fs::read(&path).expect("the record is kept"))
                .expect("json"),
        )
        .expect("a record")
    };
    eventually(
        "the taker saves the session it restored",
        || record().epoch != epoch,
        || d.tail(),
    );
    let saved = record();
    let held_by = answered_owner(&jars[0]);
    pinging.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = pinger.join();
    assert_eq!(
        held_by,
        Some(me),
        "the take-over took the jar a live process holds"
    );
    assert!(
        saved.jars.contains(&jars[0]) && saved.held == TABS,
        "the taker's save dropped the tab whose jar a live process holds: {saved:?}"
    );
}

/// #2037 at #1848's take-over: the take-over's `detached` tab, whose jar a
/// live process holds (the test, as a spyc would be), through a restart of
/// the taker (killed, then `spyc -r` while the process still holds the jar)
/// and a later `spyc -r` once it lets go. Every record names the tab while
/// its jar may run, and the later restore takes the jar back, one tab for it.
#[test]
fn a_take_overs_detached_tab_survives_a_restart() {
    let _turn = Turn::take();
    let (world, name, jars) = crashed_plain();
    let stem = jars[0].file_stem().unwrap();
    let token =
        spyc_jar::client::read_token_file(&world.state().join("spyc/jar-tokens").join(stem))
            .unwrap();
    let (owner, _) = connect_jar(&jars[0], Role::Owner, &token);
    let pinging = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let pinger = {
        let pinging = Arc::clone(&pinging);
        std::thread::spawn(move || {
            let mut n = 0;
            while pinging.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                let _ = owner.send(&Msg::Ping { n });
                std::thread::sleep(Duration::from_millis(500));
            }
            drop(owner);
        })
    };
    let me = i32::try_from(std::process::id()).unwrap();
    eventually(
        "the test owns the first jar",
        || answered_owner(&jars[0]) == Some(me),
        String::new,
    );
    let (path, epoch) = made_elsewhere(&world, &name);
    let record = || {
        Saved::parse(
            &serde_json::from_slice(&std::fs::read(&path).expect("the record is kept"))
                .expect("json"),
        )
        .expect("a record")
    };
    let mut d = spyc_r(&world, "hd");
    let number = listed(&d, &name);
    d.type_keys(&[number, b't']);
    eventually(
        "the take-over takes the jar no one owns",
        || answered_owner(&jars[1]) == Some(d.pid()),
        || d.tail(),
    );
    eventually("the taker saves", || record().epoch != epoch, || d.tail());
    let taker = record();
    assert!(
        taker.jars.contains(&jars[0]) && taker.held == TABS,
        "premise: the taker's save keeps the tab whose jar a live process holds: {taker:?}"
    );
    signal(d.pid(), rustix::process::Signal::KILL);
    let _ = d.exit();
    eventually(
        "the taker's jar has no owner",
        || ownerless(&jars[1]),
        String::new,
    );
    let (mut f, status, number) = spyc_r_row_in(&world, &name, "hf");
    spyc_r_picks(&world, &f, number);
    eventually(
        "the restart adopts the record",
        || record().pid == Some(f.pid()),
        || f.tail(),
    );
    let restarted = record();
    let still_held = answered_owner(&jars[0]) == Some(me);
    pinging.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = pinger.join();
    assert!(
        still_held,
        "premise: the test held the jar through the restart"
    );
    assert!(
        restarted.jars.contains(&jars[0]) && restarted.held == TABS,
        "the restart's save dropped the tab whose jar a live process holds: {restarted:?}; \
         row {status:?}"
    );
    signal(f.pid(), rustix::process::Signal::KILL);
    let _ = f.exit();
    eventually(
        "every jar of the session has no owner",
        || jars.iter().all(|j| ownerless(j)),
        String::new,
    );
    let (g, _, number) = spyc_r_row_in(&world, &name, "hg");
    spyc_r_picks(&world, &g, number);
    eventually(
        "the later spyc -r takes every jar back",
        || jars.iter().all(|j| answered_owner(j) == Some(g.pid())),
        || g.tail(),
    );
    let named = jars_saved_by(&world, g.pid())
        .iter()
        .filter(|j| *j == &jars[0])
        .count();
    assert_eq!(
        named, 1,
        "the later spyc's records name the held tab's jar {named} times"
    );
}
