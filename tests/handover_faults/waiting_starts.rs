//! What else can reach a tab whose start waits for a slow `spyc-jar` (#2563): a
//! disk that takes no mark, a save that lands late, a `:detach project`, an
//! `:attach` and an `:upgrade`. None starts its program twice.

use super::super::closes::Waiting;
use super::began_nothing::none_starts_beside;
use super::chk_not_begun::{gated, marks, refused, waiting_with};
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
    let home = home_running(&world, STUBBORN, true);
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
    a.type_keys(b"\x01k n\x15");
    a.type_keys(format!("{}\r", beta.display()).as_bytes());
    a.wait_drawn("beta-files.txt");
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
    let world = world_pausing_at("none-such");
    let w = a_new_tab_waits(&world);
    let before = world.starts().len();
    w.terminal.type_keys(b":upgrade\r");
    eventually("the upgraded spyc starts", || w.upgraded(), || w.noted());
    std::fs::write(&w.go, "").unwrap();
    wait_owned(&world, &w.tabs, w.own);
    assert_eq!(world.starts().len(), before, "{}", w.terminal.text());
    w.terminal.type_keys(b"\x013\x01R");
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
