//! A host's name moved to another address while connected (#2861), on a
//! scripted `ssh` whose masters stay up until they are ended.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::ssh::{Hosts, Master};
use super::super::{Failure, Ready, Ssh, Target, Way};

/// An `ssh` whose master never gets as far as its control socket: a login that
/// waits.
fn never_logs_in(dir: &Path) -> Ssh {
    let ssh = ssh(dir);
    let script = "#!/bin/sh\ncase \"$*\" in *' -V'|*'-O '*) exit 0;; esac\nexec sleep 600\n";
    crate::fork_lock::write_program(&ssh.program, script).unwrap();
    ssh
}

/// A tab's connect to a host, which waits for the login until the tab closes.
struct Connects {
    closes: Arc<AtomicBool>,
    ends: std::thread::JoinHandle<Result<(), Failure>>,
    login: Arc<Master>,
}

impl Connects {
    fn begin(hosts: &Arc<Hosts>, ssh: &Ssh, name: &'static str, alias: &'static str) -> Self {
        let closes = Arc::new(AtomicBool::new(false));
        let (theirs, ssh, closed) = (Arc::clone(hosts), ssh.clone(), Arc::clone(&closes));
        let ends = std::thread::spawn(move || {
            let wanted = move || !closed.load(Ordering::SeqCst);
            let _asking = spyc_jar::client::rest::while_wanted(wanted);
            theirs.master(&ssh, name, alias).map(|_| ())
        });
        let mut patience = crate::patience::Patience::new("the login to begin");
        let login = loop {
            let login = hosts.masters.lock().unwrap().get(name).cloned();
            if let Some(login) = login {
                break login;
            }
            patience.tick(String::new);
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        Self {
            closes,
            ends,
            login,
        }
    }

    /// The tab closes: its login, for whoever else wants it.
    fn close(self) -> Arc<Master> {
        self.closes.store(true, Ordering::SeqCst);
        let how = self.ends.join().unwrap();
        assert_eq!(how, Err(super::super::given_up::unwanted()));
        self.login
    }
}

/// A login goes on to the machine its host's name left, and ends as the last
/// tab that waits for it closes: one that waits for the name's new address
/// doesn't keep it.
#[test]
fn a_login_left_by_a_moved_name_ends_with_the_last_that_wants_it() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = never_logs_in(dir.path());
    let hosts = Arc::new(Hosts::default());
    hosts.note_way("left", way(&ssh, "first.example"));
    let tab = Connects::begin(&hosts, &ssh, "left", "first.example");
    let another = hosts.wanting("left");
    hosts.note_way("left", way(&ssh, "second.example"));
    let of_the_new = hosts.wanting("left");
    let login = tab.close();
    assert!(login.alive(), "a login another tab waits for was ended");
    drop(another);
    let runs = login.alive();
    hosts.end_all();
    drop(of_the_new);
    assert!(!runs, "the login runs on with no tab that wants it");
}

/// The same once the name has its first address back, and with it the login.
#[test]
fn a_login_a_name_came_back_to_ends_with_the_last_that_wants_it() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = never_logs_in(dir.path());
    let hosts = Arc::new(Hosts::default());
    hosts.note_way("back", way(&ssh, "first.example"));
    let tab = Connects::begin(&hosts, &ssh, "back", "first.example");
    hosts.note_way("back", way(&ssh, "second.example"));
    let left = hosts.known_as("back", "first.example");
    assert_ne!(left, "back", "premise");
    let closing = hosts.wanting(&left);
    hosts.note_way("back", way(&ssh, "first.example"));
    let login = tab.close();
    assert!(
        login.alive(),
        "a login a closed tab's end waits for was ended"
    );
    drop(closing);
    let runs = login.alive();
    hosts.end_all();
    assert!(!runs, "the login runs on with no tab that wants it");
}

/// An `ssh` in `dir` whose master makes its control socket and stays: it
/// knows every option, and says that any master answers.
fn ssh(dir: &Path) -> Ssh {
    let program = dir.join("ssh");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *' -V'|*'-O '*) exit 0;; esac\n\
         c=\"$*\"; c=\"${{c#*ControlPath=}}\"; c=\"${{c%% *}}\"\necho \"$c\" >> {} || exit 1\n\
         : > \"$c\" || exit 1; exec sleep 60\n",
        dir.join("masters").display()
    );
    crate::fork_lock::write_program(&program, script).unwrap();
    Ssh {
        program,
        ..Ssh::system(dir.join("ctl"))
    }
}

/// The control socket of each master `ssh` has started.
fn masters(dir: &Path) -> Vec<PathBuf> {
    let said = std::fs::read_to_string(dir.join("masters")).unwrap_or_default();
    said.lines().map(Into::into).collect()
}

fn way(ssh: &Ssh, alias: &str) -> Way {
    Way {
        ssh: ssh.clone(),
        alias: alias.into(),
        sources: Arc::new(|_| Err(Failure::Other("no build in this test".into()))),
    }
}

fn ready() -> Ready {
    Ready {
        target: Target::LinuxX86_64,
        runtime: String::new(),
        state: String::new(),
        entry: String::new(),
        jar: String::new(),
        jar_sha256: String::new(),
        spyc_sha256: String::new(),
        sockets: String::new(),
        home: String::new(),
        here: String::new(),
        pushed: false,
    }
}

/// The name goes to another address while the first one's connection runs:
/// that connection is given for nothing new and runs on for what uses it,
/// and the second has a socket of its own.
#[test]
fn a_name_moved_while_connected_gives_nothing_new_the_old_connection() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh(dir.path());
    let hosts = Hosts::default();
    hosts.note_way("moved", way(&ssh, "first.example"));
    let old = hosts.master(&ssh, "moved", "first.example").unwrap();
    hosts.note_ready("moved", old.link(&ssh), ready());
    assert!(hosts.connected("moved").is_some(), "premise");

    hosts.note_way("moved", way(&ssh, "second.example"));
    let given = hosts.connected("moved").map(|(link, _)| link.alias);
    assert_eq!(given, None, "the old connection is still given");
    let new = hosts.master(&ssh, "moved", "second.example").unwrap();
    assert!(old.alive(), "the connection the open tabs use was ended");
    assert_ne!(
        old.link(&ssh).control,
        new.link(&ssh).control,
        "the two connections share a socket"
    );
    hosts.note_ready("moved", new.link(&ssh), ready());
    let given = hosts.connected("moved").map(|(link, _)| link.alias);
    assert_eq!(given.as_deref(), Some("second.example"));

    hosts.end_all();
    assert!(!old.alive(), "the old connection outlives spyc's end");
}

/// A connect begun before the name moved: what it readied is noted for
/// nothing, and the old address isn't connected again.
#[test]
fn a_connect_begun_before_the_name_moved_reaches_nothing_new() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh(dir.path());
    let hosts = Hosts::default();
    hosts.note_way("moving", way(&ssh, "first.example"));
    let begun = hosts.master(&ssh, "moving", "first.example").unwrap();
    hosts.note_way("moving", way(&ssh, "second.example"));
    hosts.note_ready("moving", begun.link(&ssh), ready());
    let given = hosts.connected("moving").map(|(link, _)| link.alias);
    assert_eq!(given, None, "a connect made before the move is given");

    let started = masters(dir.path()).len();
    let stale = hosts.master(&ssh, "moving", "first.example").map(|_| ());
    assert!(stale.is_err(), "a connect to the old address was made");
    assert_eq!(
        masters(dir.path()).len(),
        started,
        "{:?}",
        masters(dir.path())
    );
    hosts.end_all();
}

/// The name goes on to a third address and back to the first: each machine it
/// left keeps its own connection, known by the address a tab was reached at, and
/// the first is the name's again with no connect.
#[test]
fn a_name_moved_twice_and_back_has_each_machines_own_connection() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh(dir.path());
    let hosts = Hosts::default();
    let at = |name: &str| hosts.connected(name).map(|(link, _)| link.alias);
    for alias in ["first.example", "second.example", "third.example"] {
        hosts.note_way("twice", way(&ssh, alias));
        let master = hosts.master(&ssh, "twice", alias).unwrap();
        hosts.note_ready("twice", master.link(&ssh), ready());
        assert_eq!(at("twice").as_deref(), Some(alias));
    }
    for alias in ["first.example", "second.example"] {
        let left = hosts.known_as("twice", alias);
        assert_eq!(at(&left).as_deref(), Some(alias));
    }
    assert_eq!(hosts.known_as("twice", "third.example"), "twice");
    assert_eq!(hosts.known_as("twice", ""), "twice", "a tab never reached");

    let started = masters(dir.path()).len();
    hosts.note_way("twice", way(&ssh, "first.example"));
    assert_eq!(at("twice").as_deref(), Some("first.example"));
    assert_eq!(hosts.known_as("twice", "first.example"), "twice");
    let third = hosts.known_as("twice", "third.example");
    assert_eq!(at(&third).as_deref(), Some("third.example"));
    hosts.master(&ssh, "twice", "first.example").unwrap();
    assert_eq!(masters(dir.path()).len(), started, "it connected again");
    hosts.end_all();
}

/// A disconnect of the name ends the connections of the machines it left, and
/// one the user disconnected before it moved stays so, until they ask.
#[test]
fn a_disconnect_is_of_the_machines_the_name_left_too() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh(dir.path());
    let hosts = Hosts::default();
    hosts.note_way("cut", way(&ssh, "first.example"));
    let first = hosts.master(&ssh, "cut", "first.example").unwrap();
    hosts.note_way("cut", way(&ssh, "second.example"));
    hosts.cut_off("cut");
    assert!(hosts.end_cut_off("cut"));
    assert!(!first.alive(), "the first machine's connection stays");
    hosts.note_way("cut", way(&ssh, "third.example"));
    for alias in ["first.example", "second.example"] {
        let left = hosts.known_as("cut", alias);
        assert_ne!(left, "cut", "premise");
        let went = hosts.master(&ssh, &left, alias).map(|_| ());
        assert_eq!(went, Err(Failure::CutOff), "{alias}");
        hosts.ask_for("cut");
        assert!(hosts.master(&ssh, &left, alias).is_ok(), "{alias}");
        hosts.cut_off("cut");
    }
    hosts.end_all();
}

/// The loop notes the way to a host at each tab it opens there: that waits for
/// no thread that starts or ends a connection.
#[test]
fn a_way_noted_again_waits_for_no_connect() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh(dir.path());
    let hosts = Arc::new(Hosts::default());
    hosts.note_way("again", way(&ssh, "first.example"));
    let held = hosts.held_as_by_a_connect();
    let (noted, seen) = std::sync::mpsc::channel();
    let (theirs, same) = (Arc::clone(&hosts), way(&ssh, "first.example"));
    let notes = std::thread::spawn(move || {
        theirs.note_way("again", same);
        noted.send(()).unwrap();
    });
    let waited = seen.recv_timeout(std::time::Duration::from_secs(20));
    drop(held);
    notes.join().unwrap();
    assert_eq!(waited, Ok(()), "the loop waits for a connect");
}
