//! A host is ready with its `spyc-jar`, and `spyc` follows (#2874): what a cut
//! leaves of it, what goes on from there, and a host with room for one session.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use super::*;

/// The far store's one entry, once there is one.
fn entry(far: &Far) -> Option<PathBuf> {
    let names = names_in(&far.store());
    let entry = names.iter().find(|name| !name.starts_with('.'));
    entry.map(|name| far.store().join(name))
}

/// How much of `spyc` its part has.
fn part(far: &Far) -> u64 {
    let part = entry(far).map(|entry| entry.join(".spyc.part"));
    part.and_then(|at| at.metadata().ok())
        .map_or(0, |m| m.len())
}

fn ready(far: &Far) -> Result<Ready, Failure> {
    let alias = far.host.client().host;
    spyc::remote::connect(&far.hosts, &far.ssh, NAME, alias, &this_build)
}

fn slow() -> Option<Far> {
    let far = Far::start_set_up(&Setup {
        relay: true,
        ..Setup::default()
    })?;
    far.host.relay().set_round_trip(Duration::from_millis(200));
    Some(far)
}

/// The host is ready while `spyc` is still on its way, under another name; and it is
/// whole once it has its own.
#[test]
fn a_host_is_ready_with_its_jar_while_spyc_follows() {
    let Some(far) = slow() else { return };
    let ready = ready(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    let entry = PathBuf::from(&ready.entry);
    assert!(ready.pushed && far.hosts.spyc_follows(NAME), "{ready:?}");
    assert_eq!(
        build_info(&entry.join("spyc-jar")).ok(),
        Some(this_builds_info())
    );
    assert!(!entry.join("spyc").exists(), "it was waited for");
    patience::until_seen(
        "a part of spyc to arrive",
        Duration::from_millis(20),
        || part(&far) > 0,
        || format!("{:?}\n{}", names_in(&entry), far.host.said()),
    );
    far.host.relay().set_round_trip(Duration::ZERO);
    assert_eq!(far.hosts.wait_for_spyc(NAME), Ok(()));
    assert!(holds_this_build(&entry));
    let mut names = names_in(&entry);
    names.sort();
    assert_eq!(names, ["spyc", "spyc-jar"], "something was left");
    assert!(!far.hosts.spyc_follows(NAME));
}

/// The link lost with a part of it there: what waits for it hears so, nothing there
/// has the name `spyc`, and the next connection sends the rest alone.
#[test]
fn a_copy_that_is_cut_is_taken_up_where_it_was() {
    let Some(mut far) = slow() else { return };
    let ready_first = ready(&far).unwrap_or_else(|f| panic!("connect: {f}"));
    let entry = PathBuf::from(&ready_first.entry);
    let waits = {
        let hosts = Arc::clone(&far.hosts);
        std::thread::spawn(move || hosts.wait_for_spyc(NAME))
    };
    patience::until_seen(
        "a part of spyc to arrive",
        Duration::from_millis(20),
        || part(&far) > 64 << 10,
        || format!("{:?}\n{}", names_in(&entry), far.host.said()),
    );
    far.host.kill_link();
    let why = waits.join().unwrap().expect_err("the link went");
    assert!(why.contains("the connection was lost"), "{why}");
    let had = part(&far);
    assert!(
        had > 0 && !entry.join("spyc").exists(),
        "{:?}",
        names_in(&entry)
    );
    far.host.reconnect();
    let again = ready(&far).unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    assert_eq!(again.entry, ready_first.entry);
    let least = part(&far);
    assert!(least >= had, "{least} of the {had} bytes that were there");
    far.host.relay().set_round_trip(Duration::ZERO);
    assert_eq!(far.hosts.wait_for_spyc(NAME), Ok(()));
    assert!(holds_this_build(&entry));
}

/// The way out waits for no copy: the connection ends with it under way.
#[test]
fn an_end_waits_for_no_copy() {
    let Some(far) = slow() else { return };
    let ready = ready(&far).unwrap_or_else(|f| panic!("connect: {f}"));
    assert!(far.hosts.spyc_follows(NAME), "premise: it follows");
    // Nothing crosses from here on, so an end that waits for it has none.
    far.host.relay().drop_link();
    let hosts = Arc::clone(&far.hosts);
    let ends = std::thread::spawn(move || hosts.end_all());
    patience::until_seen(
        "the connection to end",
        Duration::from_millis(20),
        || ends.is_finished(),
        || far.host.said(),
    );
    assert!(!PathBuf::from(&ready.entry).join("spyc").exists());
}

/// Two spycs send it once between them: the second goes on when the first ends.
#[test]
fn a_second_spyc_goes_on_when_the_first_one_ends() {
    let Some(far) = slow() else { return };
    let first = ready(&far).unwrap_or_else(|f| panic!("the first: {f}"));
    let second = Hosts::default();
    let alias = far.host.client().host;
    spyc::remote::connect(&second, &far.ssh, "another", alias, &this_build)
        .unwrap_or_else(|f| panic!("the second: {f}"));
    assert!(second.spyc_follows("another"), "premise: both wait for it");
    far.hosts.end_all();
    far.host.relay().set_round_trip(Duration::ZERO);
    assert_eq!(second.wait_for_spyc("another"), Ok(()));
    let entry = PathBuf::from(&first.entry);
    assert!(holds_this_build(&entry));
    let mut names = names_in(&entry);
    names.sort();
    assert_eq!(names, ["spyc", "spyc-jar"], "something was left");
}

/// A host that allows a connection one session has no room for a copy beside a
/// tab's start: `spyc` goes there before the host is ready.
#[test]
fn a_host_with_room_for_one_session_gets_spyc_first() {
    let Some(far) = Far::start_set_up(&Setup {
        one_session: true,
        ..Setup::default()
    }) else {
        return;
    };
    let ready = ready(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(holds_this_build(Path::new(&ready.entry)));
    assert!(!far.hosts.spyc_follows(NAME), "it has the one session");
}

/// Connect as a tab's start does, for as long as the flag this gives says that the
/// tab is there.
fn as_a_tab(far: &Far) -> (Arc<AtomicBool>, JoinHandle<Result<Ready, Failure>>) {
    let there = Arc::new(AtomicBool::new(true));
    let (hosts, ssh, tab) = (Arc::clone(&far.hosts), far.ssh.clone(), Arc::clone(&there));
    let alias = far.host.client().host;
    let connects = std::thread::spawn(move || {
        let _asking = spyc_jar::client::rest::while_wanted(move || tab.load(Ordering::SeqCst));
        spyc::remote::connect(&hosts, &ssh, NAME, alias, &this_build)
    });
    (there, connects)
}

/// Its tab closed, a start gives up the copy that a host with room for one session
/// gets first, as it does any other `ssh` it waits for.
#[test]
fn a_copy_that_goes_first_ends_with_its_tab() {
    let Some(far) = Far::start_set_up(&Setup {
        one_session: true,
        relay: true,
        ..Setup::default()
    }) else {
        return;
    };
    far.host.relay().set_round_trip(Duration::from_millis(200));
    let (there, connects) = as_a_tab(&far);
    patience::until_seen(
        "a part of spyc to arrive",
        Duration::from_millis(20),
        || part(&far) > 0,
        || far.host.said(),
    );
    there.store(false, Ordering::SeqCst);
    let went = connects.join().expect("the connect");
    assert!(went.is_err(), "it went on for nobody: {went:?}");
    let entry = entry(&far).expect("the jar's entry");
    assert!(!entry.join("spyc").exists(), "all of it was sent");
}

/// Nor does a start wait for a host that says nothing as the copy begins.
#[test]
fn a_copy_that_gets_no_word_ends_with_its_tab() {
    let Some(far) = Far::start() else { return };
    let bin = far.host.far_bin();
    let began = bin.join("held");
    // The copy's own lock alone is held, until the host's directory goes.
    fork_lock::write_program(
        bin.join("mkdir"),
        format!(
            "#!/bin/sh\ncase \"$*\" in *.spyc.sends*) : > '{}'\n{};; esac\n\
             PATH=${{PATH#*:}}\nexec mkdir \"$@\"\n",
            began.display(),
            test_programs::held_until(&bin.join("never"))
        ),
    )
    .expect("a held mkdir there");
    let (there, connects) = as_a_tab(&far);
    let look = Duration::from_millis(20);
    patience::until_seen(
        "the copy to begin",
        look,
        || began.exists(),
        || far.host.said(),
    );
    there.store(false, Ordering::SeqCst);
    patience::until_seen(
        "the start to give up",
        look,
        || connects.is_finished(),
        || far.host.said(),
    );
    assert!(connects.join().expect("the connect").is_err());
}
