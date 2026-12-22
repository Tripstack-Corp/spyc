//! #1882: two `spyc -r` restores of one saved session at once. The spyc
//! that saved it, without jars, has gone, so a restore takes the session as its own: the
//! file adopted, each tab's program started again. Only one may. The first
//! restore is held with the session read, before it acts on it
//! (`restore.read`), while the second restores the session whole; let go,
//! the first restores a copy, which starts no tab's own program (#1997), and
//! says which spyc took the session.

use super::detach_window::{hold, picker_status, signal, spyc_r_picks, spyc_r_row_in};
use super::saved_since::tabs_saved_by;
use super::*;

/// The point a restore stands at with its session read, before it acts.
const READ: &str = "restore.read";

/// A session saved by a spyc that ran its [`TABS`] tabs without jars, each
/// a program that marks its start, and was killed: nothing of it runs. The
/// session's name and the path of its file.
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
        format!("[pane]\njars = false\ntabs = [{tabs}]\n"),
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
        "premise: a spyc without jars saves its session",
        || world.saved().iter().any(mine) && world.starts().len() == TABS,
        || gone.tail(),
    );
    let name = (world.saved().into_iter().find(mine)).unwrap().name;
    signal(gone.pid(), rustix::process::Signal::KILL);
    let _ = gone.exit();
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
        let made = std::process::Command::new("mkfifo")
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
    let made = std::process::Command::new("mkfifo")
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
