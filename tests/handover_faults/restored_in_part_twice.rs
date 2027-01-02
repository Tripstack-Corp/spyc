//! #2743: a session restored in part, and again by a second `spyc -r` while
//! the first one's start of a tab is still to do anything. The tab was saved
//! as its start waited for `spyc-jar`, so the record names no jar of it: only
//! the first restore knows that it has the tab.

use super::super::dead_owner::restore_noted;
use super::super::two_restores::{fifos, session_file};
use super::chk_not_begun::{end_all, gated, marks, r_with, record, shown, waiting_with};
use super::chk_not_begun_2::with_a_project_away;
use super::*;

/// The points the first restore is held at: its start about to look whether
/// the tab's program has ended, marked nowhere; that start marked, its jar not
/// started; and its own session saved, the first one's record still whole.
const LOOKS: &str = "start.looks";
const MARKED: &str = "jar-marked";
const SAVED: &str = "restore.saved";
/// The first about to write its record without what it took.
const CUTS: &str = "restore.cuts";

/// A session whose spyc was killed as its one tab's start waited, and a
/// project of it whose directory is away: the session's name and the tab's id.
fn left_waiting(world: &World) -> (String, String) {
    let home = home_running(world, STUBBORN);
    let (mut a, _, name) = waiting_with(world, &home, 1, &[], gated);
    crash(&mut a);
    with_a_project_away(world, &name);
    let tab = &record(world, &name)["projects"][0]["tabs"][0];
    assert!(tab["jar_socket"].is_null(), "premise: no jar named: {tab}");
    let id = tab["pane_id"].as_str().unwrap().to_string();
    shown(world, &name, "its spyc killed as the start waited");
    (name, id)
}

/// The first `spyc -r`, which restores what it can of session `name` and is
/// held at each of `points`; with the directory of their FIFOs.
fn first_restore(world: &World, name: &str, points: &[&str]) -> (Spyc, PathBuf) {
    let pauses = fifos(world, "px", points);
    let vars = [
        ("SPYC_PAUSE", &*points.join(",")),
        ("SPYC_PAUSE_DIR", pauses.to_str().unwrap()),
    ];
    let x = r_with(world, "hx", &vars);
    let (status, number) = judged_row(&x, name);
    println!("first row {status}");
    x.type_keys(&[number]);
    (x, pauses)
}

/// A second `spyc -r` that restores session `name` with every directory back;
/// what it noted of that.
fn second_restore(world: &World, name: &str) -> (Spyc, String) {
    std::fs::create_dir(world.root.join("away")).unwrap();
    let y = r_with(world, "hy", &[("SPYC_PAUSE", "none-such")]);
    let (status, number) = judged_row(&y, name);
    println!("second row {status}");
    y.type_keys(&[number]);
    let said = restore_noted(world, &y);
    settles(world, &y);
    shown(world, name, "restored by the second");
    println!("second: {said}\n{}", y.tail());
    (y, said)
}

/// The session spyc `r` saved; none where it has nothing to save.
fn saved_by(world: &World, r: &Spyc) -> Option<serde_json::Value> {
    let dir = world.state().join("spyc/sessions");
    (std::fs::read_dir(dir).unwrap().flatten())
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .find(|saved| saved["pid"] == r.pid())
}

/// Wait until nothing that spyc `r` restored can still start a program: its
/// session, saved since, has each tab running, held or refused. One left with
/// no tab saves nothing, so it is asked, and says that it has none.
pub fn settles(world: &World, r: &Spyc) {
    let said = restore_noted(world, r);
    // Each is of the project in front: of all there is, when that is one.
    let one = said.contains("session restored") && !said.contains("projects");
    let without = || {
        let noted = noted_by(world, r.pid());
        let none = |l: &&String| l.contains("no pane tab is open") || l.contains("no pane open");
        noted.iter().filter(none).count()
    };
    let before = without();
    if one {
        // The same words said twice running are noted once.
        let ask = if before == 0 {
            "pane-info"
        } else {
            "why-status"
        };
        r.type_keys(format!("\x01k:{ask}\r").as_bytes());
    }
    eventually(
        &format!(
            "each tab spyc {} restored runs, is held or is refused",
            r.pid()
        ),
        || (one && without() > before) || saved_by(world, r).is_some_and(|s| at_rest(world, r, &s)),
        || format!("{said}\n{:?}\n{}", saved_by(world, r), r.tail()),
    );
}

/// Whether no tab of `saved`, spyc `r`'s session, is on its way: a program
/// that runs, in its jar or in another spyc's, has noted its start.
fn at_rest(world: &World, r: &Spyc, saved: &serde_json::Value) -> bool {
    let refused = || (noted_by(world, r.pid()).iter()).any(|l| l.contains("didn't start:"));
    let program = |tab: &serde_json::Value| {
        let in_its_jar = || pid_of(Path::new(tab["jar_socket"].as_str()?), "program_pid");
        let named = tab["jar_program"]["pid"].as_i64();
        named.or_else(|| in_its_jar().map(i64::from))
    };
    let noted = |program| (world.starts().iter()).any(|(pid, _)| i64::from(*pid) == program);
    (saved["projects"].as_array().unwrap().iter())
        .flat_map(|p| p["tabs"].as_array().unwrap())
        .all(|tab| match tab["program_state"].as_str() {
            Some("ended") => true,
            Some("running") => program(tab).map_or_else(refused, noted),
            _ => false,
        })
}

/// Whether session `saved` has a tab by the id `tab`.
fn has(saved: &serde_json::Value, tab: &str) -> bool {
    (saved["projects"].as_array().unwrap().iter())
        .flat_map(|p| p["tabs"].as_array().unwrap())
        .any(|t| t["pane_id"] == tab)
}

/// The first restore stands before its start says anything, its own session
/// saved. The second takes what the first left, and not the tab: its program
/// starts once.
#[test]
fn a_tab_one_restore_is_about_to_start_isnt_started_by_the_next() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (name, tab) = left_waiting(&world);
    let (x, pauses) = first_restore(&world, &name, &[LOOKS]);
    let looks = hold(&pauses.join(LOOKS), "the first restore's start stands");
    restore_noted(&world, &x);
    let firsts = saved_by(&world, &x).expect("the first saves its session");
    assert!(has(&firsts, &tab), "premise: the first has it: {firsts}");
    let (y, said) = second_restore(&world, &name);
    let by_second = world.starts().len();
    let seconds = saved_by(&world, &y).is_some_and(|saved| has(&saved, &tab));
    if by_second > 0 {
        end_all(&world);
    }
    assert_eq!(by_second, 0, "the second restore started it: {said}");
    drop(looks);
    eventually(
        "the first restore's start goes on",
        || !world.starts().is_empty(),
        || x.tail(),
    );
    settles(&world, &x);
    settles(&world, &y);
    let all = world.starts().len();
    end_all(&world);
    assert_eq!(all, 1, "{said}");
    assert!(!seconds, "the second has the tab too: {said}");
}

/// The mirror: the first restore's start is marked as the second reads the
/// session. The second opens no tab it could only close, and leaves the mark:
/// the first killed there, a restore of its session starts the tab, once.
#[test]
fn a_tab_one_restore_has_marked_isnt_opened_by_the_next() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (name, tab) = left_waiting(&world);
    let (mut x, pauses) = first_restore(&world, &name, &[MARKED]);
    let marked = hold(&pauses.join(MARKED), "the first restore's start is marked");
    restore_noted(&world, &x);
    let firsts = saved_by(&world, &x).expect("the first saves its session");
    assert!(has(&firsts, &tab), "premise: the first has it: {firsts}");
    let (y, said) = second_restore(&world, &name);
    let seconds = saved_by(&world, &y).is_some_and(|saved| has(&saved, &tab));
    let left = marks(&world);
    crash(&mut x);
    drop(marked);
    let (z, status, number) = spyc_r_row_in(&world, firsts["name"].as_str().unwrap(), "hz");
    println!("the first one's session: {status}");
    z.type_keys(&[number]);
    settles(&world, &z);
    shown(&world, &name, "the first killed, its session restored");
    let all = world.starts().len();
    end_all(&world);
    assert!(!seconds, "the second has a tab it can't start: {said}");
    assert!(left.iter().any(|(_, m)| m.contains(&tab)), "{left:?}");
    assert_eq!(all, 1, "{}", z.tail());
}

/// The first restore can't write what it took out of the record, which goes on
/// naming the tab: it keeps its claim, and the second restores only a copy,
/// which starts no tab's program.
#[test]
fn a_restore_that_cant_say_what_it_took_keeps_its_claim() {
    use std::os::unix::fs::PermissionsExt as _;
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (name, tab) = left_waiting(&world);
    let (x, pauses) = first_restore(&world, &name, &[LOOKS, SAVED]);
    let saved = hold(&pauses.join(SAVED), "the first has saved its own session");
    let looks = hold(&pauses.join(LOOKS), "the first restore's start stands");
    let dir = session_file(&world, &name).parent().unwrap().to_path_buf();
    let mode = |mode| {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    drop(saved);
    restore_noted(&world, &x);
    mode(0o700);
    assert!(
        has(&record(&world, &name), &tab),
        "premise: it names the tab"
    );
    let (y, said) = second_restore(&world, &name);
    let by_second = world.starts().len();
    if by_second > 0 {
        end_all(&world);
    }
    assert_eq!(by_second, 0, "the second restore started it: {said}");
    drop(looks);
    eventually(
        "the first restore's start goes on",
        || !world.starts().is_empty(),
        || x.tail(),
    );
    settles(&world, &x);
    settles(&world, &y);
    let all = world.starts().len();
    end_all(&world);
    assert_eq!(all, 1, "{said}");
    assert!(said.contains("a copy"), "{said}");
}

/// #2540, item 5: the first restore is about to take the tab out of the record,
/// which still names it. It has its claim until then, so the second restores
/// only a copy.
#[test]
fn a_restore_has_its_claim_until_the_record_is_written() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (name, tab) = left_waiting(&world);
    let (x, pauses) = first_restore(&world, &name, &[LOOKS, CUTS]);
    let looks = hold(&pauses.join(LOOKS), "the first restore's start stands");
    let cuts = hold(&pauses.join(CUTS), "the first is about to write the record");
    assert!(
        has(&record(&world, &name), &tab),
        "premise: it names the tab"
    );
    let (y, said) = second_restore(&world, &name);
    let by_second = world.starts().len();
    if by_second > 0 {
        end_all(&world);
    }
    assert_eq!(by_second, 0, "the second restore started it: {said}");
    assert!(said.contains("a copy"), "{said}");
    drop((cuts, looks));
    restore_noted(&world, &x);
    eventually(
        "the first restore's start goes on",
        || !world.starts().is_empty(),
        || x.tail(),
    );
    settles(&world, &x);
    settles(&world, &y);
    let all = world.starts().len();
    end_all(&world);
    assert_eq!(all, 1, "{said}");
    assert!(!has(&record(&world, &name), &tab), "the record names it");
}

/// The first restore is killed at `point`, its start of the tab not yet marked.
/// Both sessions are then restored, the one it read first when `record_first`,
/// each beside the other: the tab's program starts once, and one of them has it.
fn killed_at(point: &str, record_first: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (name, tab) = left_waiting(&world);
    let points = if point == LOOKS {
        &[LOOKS][..]
    } else {
        &[LOOKS, point]
    };
    let (mut x, pauses) = first_restore(&world, &name, points);
    let looks = hold(&pauses.join(LOOKS), "the first restore's start stands");
    let stands = (point != LOOKS).then(|| hold(&pauses.join(point), "the first stands"));
    if stands.is_none() {
        restore_noted(&world, &x);
    }
    let firsts = saved_by(&world, &x).expect("the first saves its session");
    assert!(has(&firsts, &tab), "premise: the first has it: {firsts}");
    let named = has(&record(&world, &name), &tab);
    assert_eq!(named, point != LOOKS, "premise: the record names it");
    crash(&mut x);
    drop((stands, looks));
    shown(&world, &name, "the first killed");
    assert_eq!(world.starts().len(), 0, "premise: nothing started");
    std::fs::create_dir(world.root.join("away")).unwrap();
    let mut sessions = [name.as_str(), firsts["name"].as_str().unwrap()];
    if !record_first {
        sessions.reverse();
    }
    let mut spycs = Vec::new();
    for (session, home) in sessions.into_iter().zip(["hy", "hz"]) {
        let (spyc, status, number) = spyc_r_row_in(&world, session, home);
        println!("{session}: {status}");
        spyc.type_keys(&[number]);
        println!("{}", restore_noted(&world, &spyc));
        settles(&world, &spyc);
        shown(&world, &name, session);
        spycs.push(spyc);
    }
    let all = world.starts().len();
    let tails: Vec<String> = spycs.iter().map(Spyc::tail).collect();
    end_all(&world);
    assert_eq!(all, 1, "{tails:#?}");
}

#[test]
fn a_restore_killed_before_the_record_is_written_has_its_tab_started_once() {
    killed_at(CUTS, true);
}

#[test]
fn a_restore_killed_before_the_record_is_written_has_its_tab_started_once_its_own_first() {
    killed_at(CUTS, false);
}

#[test]
fn a_restore_killed_before_its_start_is_marked_has_its_tab_started_once() {
    killed_at(LOOKS, true);
}

#[test]
fn a_restore_killed_before_its_start_is_marked_has_its_tab_started_once_its_own_first() {
    killed_at(LOOKS, false);
}

/// The second restore takes a project with no tab, and nothing says so on disk
/// until it saves. Killed then, that project is still in the session.
#[test]
fn a_second_restore_left_with_no_tab_loses_no_project() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (name, _) = left_waiting(&world);
    let (x, _) = first_restore(&world, &name, &[]);
    restore_noted(&world, &x);
    let away = world.root.join("away").display().to_string();
    let names_it = || {
        let projects = record(&world, &name)["projects"].clone();
        let mut projects = projects.as_array().unwrap().iter();
        projects.any(|p| p["start_dir"] == away.as_str())
    };
    assert!(names_it(), "premise: the first left the project");
    let (mut y, said) = second_restore(&world, &name);
    settles(&world, &x);
    println!("the user is told: {said}");
    assert!(names_it(), "{said}");
    crash(&mut y);
    let (z, status, number) = spyc_r_row_in(&world, &name, "hz");
    println!("{status}");
    z.type_keys(&[number]);
    let again = restore_noted(&world, &z);
    let starts = world.starts().len();
    end_all(&world);
    assert!(!again.contains("a copy"), "{again}");
    assert!(names_it(), "{again}");
    assert_eq!(starts, 1);
}
