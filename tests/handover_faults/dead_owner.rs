//! #2225: a session a handover saved as no running spyc's, whose spyc died
//! before its jars said it had gone, comes back whole: `spyc -r` takes back
//! every jar that still names the dead spyc as its owner, once each jar says
//! it has none, and restores no copy that would leave them with no owner.
//! The pick acts on what the jars say once it is made, never on what they
//! said when the picker opened.

use super::detach_window::{crash, hold, spyc_r_row_in};
use super::*;

/// What the `-r` spyc `r` noted its restore came to, once it has.
pub fn restore_noted(world: &World, r: &Spyc) -> String {
    let mut restored = None;
    eventually(
        "the -r spyc says what its restore came to",
        || {
            restored = noted_by(world, r.pid())
                .into_iter()
                .find(|l| l.contains("restored") && !l.contains("being restored"));
            restored.is_some()
        },
        || r.tail(),
    );
    restored.expect("found above")
}

/// Wait for spyc `s` to note each of its [`TABS`] tabs started in its jar.
/// A jar names its owner before that spyc's loop has the tab, and a `^d`
/// typed between the two is refused, the tab still starting.
pub fn every_tab_started(world: &World, s: &Spyc) {
    let started = || {
        noted_by(world, s.pid())
            .iter()
            .filter(|l| l.contains("tab started:"))
            .count()
    };
    eventually(
        &format!("spyc {} notes its {TABS} tabs started", s.pid()),
        || started() >= TABS,
        || format!("noted {:?}; {}", noted_by(world, s.pid()), s.tail()),
    );
}

/// `spyc` `r` owns every jar in `before`, each holding the program it held.
fn taken_back_whole(world: &World, before: &Before, r: &Spyc) {
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(world, &jars, r.pid());
    for (socket, program) in &before.jars {
        if let Err(why) = program_held(socket, *program) {
            panic!("after the -r spyc's restore: {why}");
        }
    }
}

/// A `^d` saves the session as no running spyc's, and its spyc dies at
/// `session.token-saved`, before its session's jar runs. Each jar has had
/// its owner's connection close and hasn't yet said so (held at
/// `owner-leaving`), as a jar starved under load: it still names the dead
/// spyc. `spyc -r` picks the session then: a spyc this process table shows
/// gone owns no jar, so the restore is no copy, and once the jars say their
/// owner has gone, it takes every one back.
#[test]
fn a_restore_takes_back_jars_whose_named_owner_has_died() {
    let _turn = Turn::take();
    let world = World::pausing_at("owner-leaving");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let point = "session.token-saved";
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, Some(point));
    let before = running(&world, &[(a.pid(), n)]);
    every_tab_started(&world, &a);
    let killed = a.pid();
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let fifo = world.pause_fifo();
    a.type_keys(b"\x04\x04");
    a.killed_at(&world, point);
    let saved = world.saved();
    let pick = saved
        .iter()
        .filter(|m| !m.running() && jars.iter().all(|j| m.jars.contains(j)))
        .max_by_key(|m| m.epoch)
        .unwrap_or_else(|| panic!("no saved session names {jars:?}: {saved:?}"));
    assert!(
        pick.pid.is_none(),
        "premise: the session is saved as no running spyc's: {saved:?}"
    );
    let home = world.home("restore-h", TABS);
    let r = Spyc::start(&world, spyc, (&home, &world.root), &["-r"], None);
    let mut number = None;
    eventually(
        &format!("the -r picker lists {}", pick.name),
        || {
            number = picker_number(&r.text(), &pick.name);
            number.is_some()
        },
        || r.tail(),
    );
    r.type_keys(&[number.expect("listed above")]);
    let restored = restore_noted(&world, &r);
    let naming = jars
        .iter()
        .filter(|s| pid_of(s, "owner_pid") == Some(killed))
        .count();
    let mut go = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    go.write_all(&[0; TABS]).unwrap();
    std::fs::remove_file(&fifo).unwrap();
    drop(go);
    assert_eq!(
        naming,
        jars.len(),
        "premise: as the restore was noted, every jar still named the dead spyc {killed}"
    );
    assert!(
        !restored.contains("a copy"),
        "the restore was a copy, every jar still naming the dead spyc {killed}: {restored}"
    );
    taken_back_whole(&world, &before, &r);
    no_check_fired(&world, "after the restore");
}

/// `spyc -r` opens while a `^d` hands its session over, the handing spyc
/// alive and held before its session's jar starts: the picker marks the
/// session `running`. That spyc then dies, and the session is picked: the
/// pick asks the jars again, so the session comes back whole, its jars taken
/// back, never a copy made on what the picker found as it opened.
#[test]
fn a_pick_made_once_the_handing_spyc_died_restores_the_session_whole() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("detach.jar-starting");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut a, n) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), n)]);
    every_tab_started(&world, &a);
    a.type_keys(b"\x04\x04");
    let gate = hold(&go, "the ^d worker stands before the session's jar starts");
    let name = world
        .saved()
        .into_iter()
        .find(|m| m.pid.is_none())
        .unwrap_or_else(|| panic!("premise: saved as no running spyc's: {:?}", world.saved()))
        .name;
    assert!(world.sessions().is_empty(), "premise: no session jar yet");
    let (r, status, number) = spyc_r_row_in(&world, &name, "hd");
    assert!(
        status.starts_with("running"),
        "premise: the picker marks {name}, which a live spyc hands over, running: {status:?}"
    );
    crash(&mut a);
    drop(gate);
    r.type_keys(&[number]);
    let restored = restore_noted(&world, &r);
    assert!(
        !restored.contains("a copy"),
        "the pick, made once the handing spyc had died, restored a copy on what the picker \
         found as it opened: {restored}"
    );
    taken_back_whole(&world, &before, &r);
    no_check_fired(&world, "after the restore");
}

/// The jars held as they read the first pair their owner sent
/// (`owner-pair-read`), as jars starved under load: each names its owner's
/// pid, and not yet that spyc's own word for itself (`owner_spyc`). Let go
/// once it drops, however the test ends.
struct Wordless(std::fs::File);

impl Wordless {
    /// Every jar `world` starts from here is held.
    fn hold(world: &World) -> Self {
        let mut go = std::fs::OpenOptions::new();
        Self(go.read(true).write(true).open(world.pause_fifo()).unwrap())
    }

    /// Let the [`TABS`] jars go, the FIFO removed first, so none stops there
    /// again.
    fn let_go(mut self, world: &World) {
        std::fs::remove_file(world.root.join("p/owner-pair-read")).unwrap();
        self.0.write_all(&[0; TABS]).unwrap();
    }
}

/// The line a spyc's debug log gives a jar it asked that named its owner by
/// a pid no process here has, and by no word of its own.
const NO_WORD: &str = "its owner gave no word, and no process here has its pid";

/// What the spycs of `world` wrote to their debug logs.
fn debug_log(world: &World) -> String {
    (std::fs::read_dir(world.state().join("spyc")).into_iter())
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect()
}

/// A session with a program and a codex, saved as no running spyc's by a
/// `^d` whose spyc died at `session.token-saved`. No jar has read a word its
/// owner sent, nor its connection's close: each names the dead spyc by its
/// pid alone, while the `Wordless` holds. What ran, and the session's name.
fn dead_with_no_word() -> (World, Wordless, Before, String) {
    let mut world = World::pausing_at("owner-pair-read");
    let point = "session.token-saved";
    world.knobs.push(("SPYC_HANDOVER_FAULT", point.into()));
    world.knobs.push(("SPYC_DEBUG", "1".into()));
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let _ = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"))
        .arg("--version")
        .fork_output();
    let held = Wordless::hold(&world);
    let (mut a, name, _) = super::saved_since::running(&world);
    let before = running(&world, &[(a.pid(), TABS)]);
    every_tab_started(&world, &a);
    a.type_keys(b"\x04\x04");
    a.killed_at(&world, point);
    assert!(
        (world.saved().iter()).any(|m| m.name == name && m.pid.is_none() && m.jars.len() == TABS),
        "premise: the session is saved as no running spyc's: {:?}",
        world.saved()
    );
    for s in before.jars.keys() {
        assert_eq!(
            (pid_of(s, "owner_pid"), described(s, "owner_spyc")),
            (Some(a.pid()), None),
            "premise: the jar at {} names the dead spyc by its pid alone",
            s.display()
        );
    }
    (world, held, before, name)
}

/// A jar that names its owner by a pid no process here has, and by no word,
/// may be a dead spyc's, which it hasn't seen go: `spyc -r` asks again, and
/// once the jars say their owner has gone it takes every one back. It never
/// restores a copy, which leaves them with no owner and starts the
/// session's codex a second time beside the one its jar runs.
#[test]
fn a_restore_takes_back_jars_whose_dead_owner_gave_them_no_word() {
    let _turn = Turn::take();
    let (world, held, before, name) = dead_with_no_word();
    let home = world.home("restore-h", TABS);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let r = Spyc::start(&world, spyc, (&home, &world.root), &["-r"], None);
    let mut number = None;
    eventually(
        &format!("the -r picker lists {name}"),
        || {
            number = picker_number(&r.text(), &name);
            number.is_some()
        },
        || r.tail(),
    );
    r.type_keys(&[number.expect("listed above")]);
    let restored = || {
        (noted_by(&world, r.pid()).into_iter())
            .find(|l| l.contains("restored") && !l.contains("being restored"))
    };
    // Held until the restore has read them so: it asks again, or is done.
    eventually(
        "the -r spyc asks the jars again, or restores",
        || debug_log(&world).contains(NO_WORD) || restored().is_some(),
        || r.tail(),
    );
    let early = restored();
    held.let_go(&world);
    assert_eq!(
        early, None,
        "the restore concluded, every jar naming the dead spyc by its pid alone"
    );
    let restored = restore_noted(&world, &r);
    assert!(!restored.contains("a copy"), "a copy: {restored}");
    taken_back_whole(&world, &before, &r);
    nothing_lost(&world, &before, "after the restore");
    no_check_fired(&world, "after the restore");
}

/// The jars never say more while they are asked, as one a spyc on another
/// host owns never would: the asking ends with nothing concluded. The
/// restore says it left them alone, takes none and starts nothing, and the
/// session keeps its tabs saved. Once the jars say their owner has gone, a
/// later `spyc -r` takes every one back.
#[test]
fn jars_that_never_say_whose_they_are_are_left_for_a_later_restore() {
    let _turn = Turn::take();
    let (world, held, before, name) = dead_with_no_word();
    let (mut r, status, number) = spyc_r_row_in(&world, &name, "hr");
    r.type_keys(&[number]);
    let restored = restore_noted(&world, &r);
    assert!(
        restored.contains("2 jar(s) didn't answer, left alone and kept saved for a later restore"),
        "the row said {status:?}, and the restore: {restored}"
    );
    assert!(status.starts_with("noanswer"), "the row said {status:?}");
    super::saved_since::tabs_saved_by(&world, &r);
    nothing_lost(
        &world,
        &before,
        "after the restore that left the jars alone",
    );
    for s in before.jars.keys() {
        assert_ne!(pid_of(s, "owner_pid"), Some(r.pid()), "a jar was taken");
    }
    assert!(
        (world.saved().iter())
            .any(|m| m.name == name && before.jars.keys().all(|j| m.tabs.contains(j))),
        "the session lost a tab: {:?}",
        world.saved()
    );
    crash(&mut r);
    held.let_go(&world);
    let (later, _, number) = spyc_r_row_in(&world, &name, "hl");
    later.type_keys(&[number]);
    let restored = restore_noted(&world, &later);
    assert!(!restored.contains("a copy"), "a copy: {restored}");
    taken_back_whole(&world, &before, &later);
    nothing_lost(&world, &before, "after the later restore");
    no_check_fired(&world, "after the later restore");
}
