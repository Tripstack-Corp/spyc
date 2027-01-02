//! #2435: two `spyc -r` of sessions that name one tab, the second looking for the
//! tab's jar as the first's start has that jar running and is yet to ask it for the
//! program. The first is held there (`jar-spawned`) until the second has done what
//! it does of such a jar. Of the two, one has the tab and its one program, and the
//! other says which spyc has it.

use super::super::dead_owner::restore_noted;
use super::super::two_restores::{fifos, session_file};
use super::chk_not_begun::{end_all, marks, owns, r_with, record, shown};
use super::restart_never_began::{COPY, failed_twice_in_two_sessions};
use super::*;

/// A start's jar runs, and no spyc has asked it for its program.
const SPAWNED: &str = "jar-spawned";

/// The tab's command, whose program a hangup doesn't end.
const OUTLIVES_A_HANGUP: [(&str, &str); 2] = [
    ("sh -c 'echo", "sh -c 'trap \"\" HUP; echo"),
    ("exec cat", "exec sleep 600"),
];

/// The tab's command in session `name` has each of `changes` made to it.
fn command_changed(world: &World, name: &str, changes: &[(&str, &str)]) {
    let mut saved = record(world, name);
    let command = &mut saved["projects"][0]["tabs"][0]["command"];
    let mut changed = command.as_str().unwrap().to_string();
    for (from, to) in changes {
        assert!(changed.contains(from), "premise: {from} in {changed}");
        changed = changed.replace(from, to);
    }
    *command = changed.into();
    std::fs::write(session_file(world, name), saved.to_string()).unwrap();
}

/// Whether the screen of `s` shows `what`, its spaces left out.
fn says(s: &Spyc, what: &str) -> bool {
    squeezed(&screen::shown(&s.text(), (30, 120))).contains(what)
}

/// What a tab says of a program that the process `pid` has.
fn has_it(pid: i32) -> String {
    format!("isrunninginanotherspyc(pid{pid})")
}

/// A `-r` spyc whose start of its tab stands, its jar running and not asked.
struct Held {
    spyc: Spyc,
    stands: Gate,
    jar: PathBuf,
}

impl Held {
    fn restoring(world: &World, session: &str) -> Self {
        let pauses = fifos(world, "px", &[SPAWNED]);
        let vars = [
            ("SPYC_PAUSE", SPAWNED),
            ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
        ];
        let spyc = restoring(world, "hx", session, &vars);
        let stands = hold(&pauses.join(SPAWNED), "the first's start stands");
        println!("first: {}", restore_noted(world, &spyc));
        eventually(
            "the first's jar listens",
            || world.jars().len() == 1,
            || spyc.tail(),
        );
        let jar = world.jars().remove(0);
        let held = Self { spyc, stands, jar };
        assert!(held.lock().exists(), "premise: the start has its lock");
        held
    }

    /// The lock the start holds until it is done with its jar.
    fn lock(&self) -> PathBuf {
        let mut lock = self.jar.clone().into_os_string();
        lock.push(".starting");
        lock.into()
    }
}

/// A `-r` spyc that restores `session`.
fn restoring(world: &World, home: &str, session: &str, vars: &[(&str, &str)]) -> Spyc {
    let spyc = r_with(world, home, vars);
    let (_, number) = judged_row(&spyc, session);
    spyc.type_keys(&[number]);
    spyc
}

/// The sessions of [`failed_twice_in_two_sessions`], [`COPY`] first where
/// `copy_first`, the tab's command changed by `changes`.
fn sessions(world: &World, copy_first: bool, changes: &[(&str, &str)]) -> [String; 2] {
    let name = failed_twice_in_two_sessions(world);
    let mut sessions = [name, COPY.to_string()];
    for session in &sessions {
        command_changed(world, session, changes);
    }
    if copy_first {
        sessions.reverse();
    }
    sessions
}

/// The program a spyc has in its jar, of those that run.
fn had(world: &World, s: &Spyc) -> Option<i32> {
    (running_programs(world).into_iter()).find(|p| owns(world, s, *p))
}

/// Two `-r` spycs of one tab: the first's start of it stands, and the second has the
/// tab's program or waits for that start.
fn two(world: &World, copy_first: bool, changes: &[(&str, &str)]) -> (Held, Spyc) {
    let [one, other] = sessions(world, copy_first, changes);
    let first = Held::restoring(world, &one);
    let second = restoring(world, "hy", &other, &[("SPYC_PAUSE", "none-such")]);
    println!("second: {}", restore_noted(world, &second));
    eventually(
        "the second has the tab's program, or waits for the first's start",
        || had(world, &second).is_some() || says(&second, "Thistabisalreadystarting"),
        || format!("{:?}\n{}", marks(world), second.tail()),
    );
    shown(world, &one, "the second has seen the jar");
    (first, second)
}

/// Whether a start of `s`'s failed, or its tab lost its jar.
fn lost(world: &World, s: &Spyc) -> bool {
    (noted_by(world, s.pid()).iter()).any(|l| l.contains("didn't start:")) || says(s, "(jarlost)")
}

/// The first's start goes on: one of the two has the program, and the other says so.
fn one_has_it(copy_first: bool, changes: &[(&str, &str)]) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (held, second) = two(&world, copy_first, changes);
    let first = held.spyc;
    drop(held.stands);
    let pair = || [(&first, &second), (&second, &first)];
    let one_has = || {
        (pair().into_iter())
            .any(|(has, other)| had(&world, has).is_some() && says(other, &has_it(has.pid())))
    };
    let lost = || lost(&world, &first) || lost(&world, &second);
    eventually(
        "one has the program and the other says so, or a tab is lost",
        || one_has() || lost(),
        || format!("{}\n{}", first.tail(), second.tail()),
    );
    let (has, lost, starts) = (one_has(), lost(), world.starts());
    let runs = running_programs(&world);
    let said = format!("{:?}\n{}\n{}", marks(&world), first.tail(), second.tail());
    end_all(&world);
    assert!(
        has && !lost && starts.len() == 1 && runs.len() == 1,
        "one has the program and the other says so: {has}; a tab is lost: {lost}; started: \
         {starts:?}; running: {runs:?}\n{said}"
    );
}

#[test]
fn one_of_two_restores_has_a_tab_whose_jar_the_other_is_starting() {
    one_has_it(false, &[]);
}

#[test]
fn one_of_two_restores_has_a_tab_whose_jar_the_other_sessions_is_starting() {
    one_has_it(true, &[]);
}

/// Its jar killed, such a program would run on, and no spyc could reach it.
#[test]
fn a_program_that_outlives_a_hangup_is_one_restores_as_the_other_starts_its_jar() {
    one_has_it(false, &OUTLIVES_A_HANGUP);
}

/// The second has the tab and the one program that runs, the first's start over.
fn the_second_has_it(world: &World, second: &Spyc) {
    eventually(
        "the second has the tab's program, or has lost it",
        || had(world, second).is_some() || lost(world, second),
        || format!("{:?}\n{}", marks(world), second.tail()),
    );
    let (has, runs) = (had(world, second), running_programs(world));
    let said = format!("{:?}\n{}", marks(world), second.tail());
    end_all(world);
    assert!(
        has.is_some() && runs.len() == 1,
        "the second has {has:?} of {runs:?}\n{said}"
    );
}

/// The first's tab is closed as its start stands: its jar goes, having started no
/// program. Nothing shows the second that none ran, so it says that and starts none.
#[test]
fn a_tab_closed_as_it_starts_takes_no_program_from_the_other_restore() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (held, second) = two(&world, false, &[]);
    let lock = held.lock();
    let first = &held.spyc;
    let tab = || screen::shown(&first.text(), (30, 120)).contains("[1]");
    eventually("premise: the first has a tab", tab, || first.tail());
    let from = first.text().len();
    first.type_keys(b"\x01x");
    eventually(
        "the first asks whether to close the tab",
        || squeezed(&first.text()[from..]).contains("[y/N]"),
        || first.tail(),
    );
    first.type_keys(b"y");
    eventually("the first has no tab", || !tab(), || first.tail());
    drop(held.stands);
    eventually(
        "the first's start is done with its jar",
        || !lock.exists(),
        || first.tail(),
    );
    let refuses = || says_no_restart(&squeezed(&screen::shown(&second.text(), (30, 120))));
    // Its log has the words before its screen does.
    eventually(
        "the second says why it starts nothing, or starts a program",
        || refuses() || !world.starts().is_empty(),
        || second.tail(),
    );
    println!("second: {:?}", noted_by(&world, second.pid()));
    println!("{}", screen::shown(&second.text(), (30, 120)));
    let (refuses, starts) = (refuses(), world.starts());
    end_all(&world);
    assert!(
        refuses && starts.is_empty(),
        "the second says why it starts nothing: {refuses}; started: {starts:?}"
    );
}

/// The first is killed as its start stands: its lock goes with it, and the second
/// waits no more.
#[test]
fn a_tab_whose_starter_is_killed_is_the_other_restores() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (mut held, second) = two(&world, false, &[]);
    crash(&mut held.spyc);
    the_second_has_it(&world, &second);
    assert_eq!(world.starts().len(), 1, "{}", second.tail());
}

/// An older spyc takes such a jar without a look at the start's lock. The start
/// leaves it the jar and its program, and the tab says who has them.
#[test]
fn a_start_leaves_its_jar_to_an_older_spyc_that_has_taken_it() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let [one, _] = sessions(&world, false, &OUTLIVES_A_HANGUP);
    let held = Held::restoring(&world, &one);
    let tokens = world.state().join("spyc/jar-tokens");
    let token = std::fs::read(tokens.join(held.jar.file_stem().unwrap())).unwrap();
    let older = connect_jar(&held.jar, Role::Owner, token.trim_ascii());
    started(&world, 1, &held.spyc);
    let program = world.starts()[0].0;
    let (first, me) = (held.spyc, i32::try_from(std::process::id()).unwrap());
    drop(held.stands);
    eventually(
        "the first's tab says who has the program, or is lost",
        || says(&first, &has_it(me)) || lost(&world, &first),
        || first.tail(),
    );
    let told = says(&first, &has_it(me)) && !lost(&world, &first);
    let has = (world.jars().iter())
        .any(|s| pid_of(s, "program_pid") == Some(program) && pid_of(s, "owner_pid") == Some(me));
    let (runs, kept) = (
        running_programs(&world),
        tokens.join(held.jar.file_stem().unwrap()),
    );
    let token_kept = std::fs::read(kept).is_ok_and(|t| t == token);
    drop(older);
    end_all(&world);
    assert!(
        told && has && token_kept && runs == [program],
        "the tab says who has it: {told}; the older spyc has it: {has}; its token is kept: \
         {token_kept}; running: {runs:?}\n{}",
        first.tail()
    );
}
