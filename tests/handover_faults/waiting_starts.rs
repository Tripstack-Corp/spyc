//! What else can reach a tab whose start waits for a slow `spyc-jar` (#2563): a
//! disk that takes no mark, a save that lands late, a `:detach project`, an
//! `:attach` and an `:upgrade`. None starts its program twice.

use super::super::closes::Waiting;
use super::super::detach_window::{Stopped, listed};
use super::super::saved_since::tabs_saved_by;
use super::super::two_restores::session_file;
use super::began_nothing::none_starts_beside;
use super::chk_not_begun::{end_all, gated, marks, owns, r_with, refused, shown, waiting_with};
use super::not_begun::marks_of_waiting;
use super::*;

/// The tokens' directory takes no write as the start waits, as on a full disk:
/// no mark says that nothing had begun, so `spyc -r` starts nothing.
#[test]
fn a_start_that_cant_be_marked_as_it_waits_is_refused_after_a_crash() {
    use std::os::unix::fs::PermissionsExt as _;
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &spyc).unwrap();
    let (asked, go) = (world.root.join("jar-asked"), world.root.join("jar-go"));
    let slow = gated(&asked, &go, Path::new(env!("CARGO_BIN_EXE_spyc-jar")));
    write_program(bin.join("spyc-jar"), slow).unwrap();
    let tokens = world.state().join("spyc/jar-tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    let mode = |m| std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    let home = world.home("ha", 1);
    let mut a = Spyc::start(&world, &spyc, (&home, &world.project("alpha")), &[], None);
    eventually(
        "spyc asks the slow spyc-jar",
        || asked.exists(),
        || a.tail(),
    );
    saved_as(&world, "starting", &a);
    assert!(
        marks(&world).is_empty(),
        "premise: no mark could be written"
    );
    let name = session_name(&world);
    crash(&mut a);
    std::fs::write(&go, "").unwrap();
    mode(0o700);
    let (r, _, number) = spyc_r_row_in(&world, &name, "hr");
    r.type_keys(&[number]);
    eventually(
        "it refuses, or starts",
        || refused(&r) || !world.starts().is_empty(),
        || r.tail(),
    );
    assert_eq!(world.starts().len(), 0, "{}", r.tail());
}

/// A start is marked as one that began nothing only once the program its tab had
/// is found ended: killed before that, its mark would have `spyc -r` start one
/// beside it.
#[test]
fn a_start_isnt_marked_before_it_looks_for_its_tabs_last_program() {
    let _turn = Turn::take();
    let (world, looks) = World::pausing_spyc_at("start.looks");
    let home = world.home("ha", 1);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let a = Spyc::start(&world, spyc, (&home, &world.project("alpha")), &[], None);
    let held = hold(&looks, "the start stands before its look");
    assert!(marks_of_waiting(&world).is_empty(), "{}", a.tail());
    std::fs::remove_file(&looks).unwrap();
    drop(held);
    started(&world, 1, &a);
    end_all(&world);
}

/// A save composed as the tab waits reaches the disk once its program runs, and
/// spyc is killed before the next: the mark says what runs.
#[test]
fn a_save_made_as_a_tab_waited_that_lands_late_starts_no_second() {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave,autosave.writing");
    let writing = fifo(&world, "autosave.writing");
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let spyc = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &spyc).unwrap();
    let (asked, go) = (world.root.join("jar-asked"), world.root.join("jar-go"));
    let slow = gated(&asked, &go, Path::new(env!("CARGO_BIN_EXE_spyc-jar")));
    write_program(bin.join("spyc-jar"), slow).unwrap();
    let home = home_running(&world, STUBBORN);
    let mut a = Spyc::start(&world, &spyc, (&home, &world.project("alpha")), &[], None);
    eventually(
        "spyc asks the slow spyc-jar",
        || asked.exists(),
        || a.tail(),
    );
    let late = hold(&writing, "the save made as the tab waits stands");
    let next = fifo(&world, "autosave");
    std::fs::write(&go, "").unwrap();
    started(&world, 1, &a);
    let first = world.starts()[0].0;
    marked_as_running(&world, first, &a);
    drop(late);
    let held = hold(&next, "the save after it stands");
    saved_as(&world, "starting", &a);
    let jar = jar_of_program(&world, first);
    crash(&mut a);
    kill_now(jar);
    drop(held);
    std::fs::remove_file(&next).unwrap();
    assert!(alive(first), "premise: the program runs on");
    none_starts_beside(&world, &session_name(&world), first);
}

/// `:detach project` of the project whose tab waits: refused, and the tab
/// starts where it is, once.
#[test]
fn a_project_whose_tab_waits_stays_and_its_tab_starts_once() {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let (a, go, _) = waiting_with(&world, &world.home("ha", 1), 1, &[], gated);
    let beta = world.project("beta");
    // Drawn, it reads its keys: a terminal not yet raw takes the ^U itself.
    a.wait_drawn("alpha-files.txt");
    a.type_keys(b"\x01k n\x15");
    // spyc drops a `k` typed within 60 ms of `^a k`, and beta's path may hold one.
    a.wait_drawn("open project");
    std::thread::sleep(Duration::from_millis(100));
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
    // Opened, it may have the keys.
    eventually(
        "beta's own tab waits too",
        || marks_of_waiting(&world).len() == 2,
        || a.tail(),
    );
    a.type_keys(b"\x01k:detach project alpha\r");
    a.wait_drawn("still starting");
    std::fs::write(&go, "").unwrap();
    started(&world, 2, &a);
    std::thread::sleep(Duration::from_secs(2));
    let alpha = world.root.join("alpha").canonicalize().unwrap();
    let of_alpha = |s: &&(i32, PathBuf)| s.1 == alpha;
    assert_eq!(world.starts().iter().filter(of_alpha).count(), 1);
    assert_eq!(world.starts().len(), 2, "{:?}", world.starts());
    assert_eq!(world.sessions().len(), 0, "a session was made of it");
}

/// A session whose spyc has a new tab that waits for a slow `spyc-jar`, a save
/// made meanwhile.
fn a_new_tab_waits(world: &World) -> Waiting {
    let w = Waiting::on_a_slow_spyc_jar(world);
    let runs = STUBBORN.replace(
        "NOTE",
        &format!("echo $$ $(pwd -P) >> {}", world.starts_file().display()),
    );
    let script = world.root.join("new-tab");
    write_program(&script, format!("#!/bin/sh\n{runs}\n")).unwrap();
    let keys = format!("\x01c\x15{}\r\x01k", script.display());
    w.terminal.type_keys(keys.as_bytes());
    eventually(
        "the new tab waits, marked, in a save",
        || {
            let tabs = saved_tabs(world);
            let waits = marks_of_waiting(world);
            waits
                .iter()
                .any(|id| tabs.iter().any(|t| t["pane_id"] == *id))
        },
        || format!("{:?}\n{}", saved_tabs(world), w.terminal.text()),
    );
    w
}

/// `:upgrade` in place as a new tab waits: the spyc before it began nothing for
/// that tab, which comes back as one that ended, and `^a R` starts it, once.
#[test]
fn an_upgrade_as_a_tab_waits_leaves_it_to_restart_once() {
    let _turn = Turn::take();
    let world = world_pausing_at("upgrade.exec");
    let w = a_new_tab_waits(&world);
    let before = world.starts().len();
    let goes = fifo(&world, "upgrade.exec");
    w.terminal.type_keys(b":upgrade\r");
    // Its wait given up, the start ends before the spyc does.
    let held = hold(&goes, "the upgrade stands before its new image");
    std::thread::sleep(Duration::from_secs(2));
    std::fs::remove_file(&goes).unwrap();
    drop(held);
    eventually("the upgraded spyc starts", || w.upgraded(), || w.noted());
    std::fs::write(&w.go, "").unwrap();
    wait_owned(&world, &w.tabs, w.own);
    assert_eq!(world.starts().len(), before, "{}", w.terminal.text());
    // The upgraded spyc may still be opening it.
    eventually(
        "the tab says what ^a R does",
        || {
            w.terminal.type_keys(b"\x013");
            let (_, rest) = ended_tab::divider_and_rest(&w.terminal.text());
            rest.contains(&squeezed("^a R starts it"))
        },
        || format!("{}\n{}", w.terminal.text(), w.noted()),
    );
    w.terminal.type_keys(b"\x01R");
    eventually(
        "the tab starts",
        || world.starts().len() > before,
        || format!("{}\n{}", w.terminal.text(), w.noted()),
    );
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(world.starts().len(), before + 1, "{}", w.terminal.text());
}

/// `:attach` of a session as a new tab of it waits: whoever has the tab in the
/// end, its program starts at most once, and the others start no more.
fn attached_as_a_tab_waits(what: &str) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let w = a_new_tab_waits(&world);
    let before = world.starts().len();
    let name = session_name(&world);
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let home = world.home("hb", 0);
    let b = Spyc::start(&world, spyc, (&home, &world.project("beta")), &[], None);
    b.wait_drawn("beta-files.txt");
    b.type_keys(format!(":attach {what} {name}\r").as_bytes());
    std::thread::sleep(Duration::from_secs(4));
    println!("{}\n==\n{}", b.tail(), w.noted());
    let gone = !alive(w.own);
    std::fs::write(&w.go, "").unwrap();
    let owner = if gone { b.pid() } else { w.own };
    wait_owned(&world, &w.tabs, owner);
    std::thread::sleep(Duration::from_secs(4));
    println!("the giver went: {gone}; {}\n==\n{}", b.tail(), w.noted());
    let new = world.starts().len() - before;
    println!("VERDICT {what}: the giver went {gone}, new starts {new}");
    assert!(
        if gone { new <= 1 } else { new == 1 },
        "{:?}",
        world.starts()
    );
}

#[test]
fn an_attached_project_whose_tab_waits_starts_it_once() {
    attached_as_a_tab_waits("project");
}

#[test]
fn attached_tabs_of_which_one_waits_start_it_once() {
    attached_as_a_tab_waits("tab");
}

/// Two tabs, one restarted since the save, spyc killed. `spyc -r` takes one
/// back and keeps the other, the restarted one or not, whose jar doesn't
/// answer, for a later restore, which starts nothing.
fn restarted_and_part_restored(keeps_the_restarted: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("autosave");
    let mut a = one_tab_in(&world, &world.home("ha", 2));
    started(&world, 2, &a);
    eventually(
        "a save names both programs",
        || {
            let tabs = saved_tabs(&world);
            tabs.len() == 2 && tabs.iter().all(|t| t["jar_program"].is_object())
        },
        || format!("{:?}\n{}", saved_tabs(&world), a.tail()),
    );
    let name = session_name(&world);
    let save = fifo(&world, "autosave");
    restart(&a);
    started(&world, 3, &a);
    let again = world.starts()[2].0;
    marked_as_running(&world, again, &a);
    let held = hold(&save, "the save that would name it stands");
    crash(&mut a);
    drop(held);
    std::fs::remove_file(&save).unwrap();
    let kept = *(running_programs(&world).iter())
        .find(|p| (**p == again) == keeps_the_restarted)
        .expect("both run on");
    let taken = *(running_programs(&world).iter())
        .find(|p| **p != kept)
        .expect("the other");
    let first = (world.jars().into_iter())
        .find(|s| pid_of(s, "program_pid") == Some(kept))
        .expect("the kept one's jar");
    let stopped = Stopped::jars(std::slice::from_ref(&first));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, root) = (world.home("hk", 0), &world.root);
    let mut k = Spyc::start(&world, spyc, (&home, root), &["-r"], None);
    let number = listed(&k, &name);
    k.type_keys(&[number]);
    eventually(
        "it has the one that answers",
        || owns(&world, &k, taken),
        || k.tail(),
    );
    eventually(
        "the restore keeps the jar that didn't answer for a later one",
        || squeezed(&k.text()).contains("keptsavedforalaterrestore"),
        || k.tail(),
    );
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "restored but for the first");
    drop(stopped);
    starts_no_more(&world, &name, (3, 2), &mut k);
}

/// `spyc -r` of `name`, `k` having restored a part of it: `ran` programs were
/// started in all, and so many run, before and after.
fn starts_no_more(world: &World, name: &str, ran: (usize, usize), k: &mut Spyc) {
    let (z, status, number) = spyc_r_row_in(world, name, "hz");
    println!("row {status}");
    z.type_keys(&[number]);
    std::thread::sleep(Duration::from_secs(8));
    shown(world, name, "after the later restore");
    let seen = (world.starts().len(), running_programs(world).len());
    let said = z.tail();
    end_all(world);
    let _ = k.child.kill();
    println!("VERDICT (started, running) {seen:?}, expected {ran:?}");
    assert_eq!(seen, ran, "(started, running) {said}");
}

#[test]
fn a_tab_restarted_since_its_save_and_taken_back_isnt_started_by_a_later_restore() {
    restarted_and_part_restored(false);
}

#[test]
fn a_tab_restarted_since_its_save_and_kept_isnt_started_by_a_later_restore() {
    restarted_and_part_restored(true);
}

/// `spyc -r`, a project's directory away, of a session whose tab's program has
/// ended. With `told`, a quit ended that and the restore starts the tab at once:
/// it runs before the rest of the session is saved again. Without, the tab is left
/// ended, before that save and after, and `^a R` starts it there. The record loses
/// the tab all the same, and a later restore starts none.
fn part_restored(told: bool) {
    let _turn = Turn::take();
    let world = world_pausing_at("none-such");
    let mut a = one_tab(&world);
    saved_as(&world, "running", &a);
    let name = session_name(&world);
    let program = world.starts()[0].0;
    let jar = jar_of_program(&world, program);
    crash(&mut a);
    kill_now(jar);
    eventually("its program ends", || !alive(program), String::new);
    let file = session_file(&world, &name);
    let text = std::fs::read_to_string(&file).unwrap();
    let mut saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    let first = saved["projects"][0].to_string();
    let here = world.root.join("alpha").display().to_string();
    let away = world.root.join("away").display().to_string();
    let mut second: serde_json::Value = serde_json::from_str(&first.replace(&here, &away)).unwrap();
    second["id"] = "01a2b32c-0000-7000-8000-000000000001".into();
    let tab = &mut second["tabs"][0];
    tab["pane_id"] = "01a2b32c-0000-7000-8000-000000000002".into();
    tab["jar_socket"] = world.root.join("away.sock").to_str().unwrap().into();
    if told {
        saved["projects"][0]["tabs"][0]["program_state"] = "told_to_end".into();
    }
    saved["projects"].as_array_mut().unwrap().push(second);
    std::fs::write(&file, saved.to_string()).unwrap();

    let go = fifo(&world, "restore.saved");
    let mut k = r_with(&world, "hk", &[("SPYC_PAUSE", "restore.saved")]);
    let (_, number) = judged_row(&k, &name);
    k.type_keys(&[number]);
    let held = hold(&go, "the restore stands, its own session saved");
    if told {
        started(&world, 2, &k);
        marked_as_running(&world, world.starts()[1].0, &k);
    } else {
        assert_eq!(world.starts().len(), 1, "the restore ran it again");
    }
    drop(held);
    std::fs::remove_file(&go).unwrap();
    if !told {
        left_ended(&world, 1, &k);
        start_ended(&k);
    }
    started(&world, 2, &k);
    std::thread::sleep(Duration::from_secs(4));
    shown(&world, &name, "restored but for the project away");
    // That save took the start's mark: it names the program itself.
    let second = world.starts()[1].0;
    let mine = tabs_saved_by(&world, &k);
    assert!(
        mine.len() == 1 && mine[0]["jar_program"]["pid"] == second,
        "premise: its session names what runs: {mine:?}"
    );
    let id = saved["projects"][0]["tabs"][0]["pane_id"].as_str().unwrap();
    let left = std::fs::read_to_string(&file).unwrap();
    assert!(!id.is_empty() && !left.contains(id), "still there: {left}");
    assert!(
        left.contains("01a2b32c-0000-7000-8000-000000000002"),
        "{left}"
    );
    starts_no_more(&world, &name, (2, 1), &mut k);
}

#[test]
fn a_tab_a_part_restore_starts_at_once_isnt_started_by_a_later_restore() {
    part_restored(true);
}

#[test]
fn a_tab_started_by_hand_after_a_part_restore_isnt_started_by_a_later_restore() {
    part_restored(false);
}
