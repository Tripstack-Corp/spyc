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
    spyc::remote::connect(&far.hosts, &far.ssh, NAME, alias, &this_build_whole)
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
    assert!(holds_this_build_whole(&entry));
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
    assert!(holds_this_build_whole(&entry));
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
    spyc::remote::connect(&second, &far.ssh, "another", alias, &this_build_whole)
        .unwrap_or_else(|f| panic!("the second: {f}"));
    assert!(second.spyc_follows("another"), "premise: both wait for it");
    far.hosts.end_all();
    far.host.relay().set_round_trip(Duration::ZERO);
    assert_eq!(second.wait_for_spyc("another"), Ok(()));
    let entry = PathBuf::from(&first.entry);
    assert!(holds_this_build_whole(&entry));
    let mut names = names_in(&entry);
    names.sort();
    assert_eq!(names, ["spyc", "spyc-jar"], "something was left");
}

/// A host with no room for `spyc` beside its jar: who waits for it hears that it can't
/// be written and where, and the next who asks has it sent again.
#[test]
fn a_host_with_no_room_for_spyc_says_so_and_is_asked_again() {
    let Some(far) = Far::start() else { return };
    let cat = far.host.far_bin().join("cat");
    fork_lock::write_program(
        &cat,
        "#!/bin/sh\nif test \"$1\" = -; then head -c 65536; exit 1; fi\n\
         PATH=${PATH#*:}\nexec cat \"$@\"\n",
    )
    .expect("a cat that fills the disk there");
    let ready = ready(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    let why = far.hosts.wait_for_spyc(NAME).expect_err("it has no room");
    assert!(
        why.contains("can't write spyc's store") && why.contains("/jar-bin"),
        "{why}"
    );
    let entry = PathBuf::from(&ready.entry);
    std::fs::remove_file(&cat).expect("room again");
    assert_eq!(far.hosts.wait_for_spyc(NAME), Ok(()));
    assert!(holds_this_build_whole(&entry));
}

/// One spyc sends it once: a tab that connects while it follows starts no other copy.
/// Each copy's script takes the lock there, so each `mkdir` of that is one begun, and a
/// connect returns only once its own has said something.
#[test]
fn a_second_tab_starts_no_other_copy() {
    let Some(far) = Far::start() else { return };
    let noted = far.host.far_bin().join("locks");
    fork_lock::write_program(
        far.host.far_bin().join("mkdir"),
        format!(
            "#!/bin/sh\ncase \"$*\" in *.spyc.sends) echo lock >> '{}';; esac\n\
             PATH=${{PATH#*:}}\nexec mkdir \"$@\"\n",
            noted.display()
        ),
    )
    .expect("a mkdir that notes there");
    let held = far.host.hold_far_back_with("cat", "-");
    for tab in ["first", "second"] {
        ready(&far).unwrap_or_else(|f| panic!("the {tab}: {f}\n{}", far.host.said()));
        assert!(
            far.hosts.spyc_follows(NAME),
            "premise: it follows the {tab}"
        );
        let locks = std::fs::read_to_string(&noted).expect("a copy began");
        assert_eq!(locks.lines().count(), 1, "after the {tab}");
    }
    held.go();
    assert_eq!(far.hosts.wait_for_spyc(NAME), Ok(()));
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
    assert!(holds_this_build_whole(Path::new(&ready.entry)));
    assert!(!far.hosts.spyc_follows(NAME), "it has the one session");
}

/// Have spyc's `ssh` refuse a session to the first `refusals` looks at the entry once
/// `spyc` is there, in `ssh`'s words for it. The file this gives has a line for each.
fn refuses_after_the_copy(far: &mut Far, refusals: u32) -> PathBuf {
    let dir = far.host.local_dir();
    let refused = dir.join("refused");
    std::fs::write(&refused, "").expect("a file");
    let program = dir.join("ssh-refused");
    let real = std::mem::replace(&mut far.ssh.program, program);
    fork_lock::write_program(
        &far.ssh.program,
        format!(
            "#!/bin/sh\n\
             case \"$*\" in *build-info*) ;; *) exec '{real}' \"$@\";; esac\n\
             if ls '{store}'/*/spyc >/dev/null 2>&1 && [ $(wc -l < '{refused}') -lt {refusals} ]; then\n\
             echo refused >> '{refused}'\n\
             echo 'mux_client_request_session: session request failed: Session open refused by peer' >&2\n\
             exit 255; fi\n\
             exec '{real}' \"$@\"\n",
            real = real.display(),
            refused = refused.display(),
            store = far.store().display(),
        ),
    )
    .expect("an ssh that is refused");
    refused
}

/// The session of a copy that went first may not be free yet as its `ssh` ends: the look
/// that follows is asked once more where the host refused it a session. A host that
/// refuses again fails the connect, in its words.
#[test]
fn a_look_refused_just_after_the_copy_is_asked_once_more() {
    for refusals in [1, 9] {
        let Some(mut far) = Far::start_set_up(&Setup {
            one_session: true,
            ..Setup::default()
        }) else {
            return;
        };
        let refused = refuses_after_the_copy(&mut far, refusals);
        let went = connect_bounded(&far);
        let asked = std::fs::read_to_string(refused).unwrap().lines().count();
        if refusals == 1 {
            let ready = went.unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
            assert!(holds_this_build(Path::new(&ready.entry)));
            assert_eq!(asked, 1, "premise: it was refused");
        } else {
            let why = went.expect_err("it was refused twice").to_string();
            assert!(why.contains("refused by peer"), "{why}");
            assert_eq!(asked, 2);
        }
    }
}

/// Connect as a tab's start does, for as long as the flag this gives says that the
/// tab is there.
fn as_a_tab(far: &Far) -> (Arc<AtomicBool>, JoinHandle<Result<Ready, Failure>>) {
    let there = Arc::new(AtomicBool::new(true));
    let (hosts, ssh, tab) = (Arc::clone(&far.hosts), far.ssh.clone(), Arc::clone(&there));
    let alias = far.host.client().host;
    let connects = std::thread::spawn(move || {
        let _asking = spyc_jar::client::rest::while_wanted(move || tab.load(Ordering::SeqCst));
        spyc::remote::connect(&hosts, &ssh, NAME, alias, &this_build_whole)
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

/// The far `sync` hangs for `spyc` alone, whose jar is there by then: its pid is
/// noted in the file this gives.
fn sync_hangs(far: &Far) -> PathBuf {
    let bin = far.host.far_bin();
    let noted = far.host.local_dir().join("hung");
    fork_lock::write_program(
        bin.join("sync"),
        format!(
            "#!/bin/sh\ncase \"$*\" in *.spyc.part*) echo $$ >> '{}' || exit 1\n{};; esac\n\
             PATH=${{PATH#*:}}\nexec sync \"$@\"\n",
            noted.display(),
            test_programs::held_until(&bin.join("never"))
        ),
    )
    .expect("a held sync there");
    noted
}

/// The user disconnects the host with `spyc` on its way: the copy ends, and the next
/// connect goes on with the part.
#[test]
fn a_disconnect_ends_the_copy_and_the_next_connect_goes_on_with_it() {
    let Some(far) = slow() else { return };
    let first = ready(&far).unwrap_or_else(|f| panic!("connect: {f}"));
    let entry = PathBuf::from(&first.entry);
    let waits = {
        let hosts = Arc::clone(&far.hosts);
        std::thread::spawn(move || hosts.wait_for_spyc(NAME))
    };
    patience::until_seen(
        "a part of spyc to arrive",
        Duration::from_millis(20),
        || part(&far) > 64 << 10,
        || far.host.said(),
    );
    far.hosts.cut_off(NAME);
    assert!(far.hosts.end_cut_off(NAME));
    let why = waits.join().unwrap().expect_err("it was disconnected");
    assert!(why.contains("the connection was lost"), "{why}");
    let had = part(&far);
    assert!(had > 0 && !entry.join("spyc").exists(), "{had}");
    far.hosts.ask_for(NAME);
    ready(&far).unwrap_or_else(|f| panic!("again: {f}\n{}", far.host.said()));
    let least = part(&far);
    assert!(least >= had, "{least} of the {had} bytes that were there");
    far.host.relay().set_round_trip(Duration::ZERO);
    assert_eq!(far.hosts.wait_for_spyc(NAME), Ok(()));
    assert!(holds_this_build_whole(&entry));
}

/// What hangs there as `spyc` is placed ends with the connection that sent it.
#[test]
fn a_disconnect_ends_what_hangs_as_spyc_is_placed() {
    let Some(far) = Far::start() else { return };
    let noted = sync_hangs(&far);
    ready(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    let pids = hangs::pids(&noted);
    far.hosts.cut_off(NAME);
    assert!(far.hosts.end_cut_off(NAME));
    hangs::all_end(&noted);
    assert_eq!(pids.len(), 1, "{pids:?}");
}

/// A copy that stands still is given up at its limit, and whoever waits for `spyc`
/// hears why. What hung there ends, the connection stays, and the next who needs it
/// has it by the same one.
#[test]
fn a_copy_that_stands_still_is_given_up_and_tried_again() {
    let Some(mut far) = Far::start() else { return };
    let noted = sync_hangs(&far);
    far.ssh.waits.push = Duration::from_secs(10);
    let first = ready(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    let waits = {
        let hosts = Arc::clone(&far.hosts);
        std::thread::spawn(move || hosts.wait_for_spyc(NAME))
    };
    hangs::pids(&noted);
    // The one that hangs goes on, and the next try has the system's.
    std::fs::remove_file(far.host.far_bin().join("sync")).expect("take it away");
    patience::until_seen(
        "the copy to be given up",
        Duration::from_millis(20),
        || waits.is_finished(),
        || far.host.said(),
    );
    let why = waits.join().unwrap().expect_err("it was placed");
    let says = "the host didn't answer within 10 s while sending spyc";
    assert_eq!(why, says);
    hangs::all_end(&noted);
    assert_eq!(far.hosts.wait_for_spyc(NAME), Ok(()));
    assert!(holds_this_build_whole(Path::new(&first.entry)));
    assert_eq!(far.host.connections(), 2, "the harness's and spyc's");
}

/// Where `spyc` goes first, for want of a second session, the connect ends at that
/// limit too, and the next one finishes.
#[test]
fn a_copy_that_goes_first_and_stands_still_is_given_up() {
    let Some(mut far) = Far::start_set_up(&Setup {
        one_session: true,
        ..Setup::default()
    }) else {
        return;
    };
    let noted = sync_hangs(&far);
    far.ssh.waits.push = Duration::from_secs(10);
    let went = connect_bounded(&far).expect_err("it was placed");
    let says = "the host didn't answer within 10 s while sending spyc";
    assert_eq!(went.to_string(), says, "{}", far.host.said());
    hangs::all_end(&noted);
    std::fs::remove_file(far.host.far_bin().join("sync")).expect("take it away");
    let ready = connect_bounded(&far).unwrap_or_else(|f| panic!("{f}\n{}", far.host.said()));
    assert!(holds_this_build(Path::new(&ready.entry)));
}
