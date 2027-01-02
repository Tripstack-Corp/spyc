//! What hangs as a host is connected (#2690), on a scripted `ssh`: each wait
//! ends with the want of it, at its limit and by the user's disconnect, and
//! the program that hung goes with it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::super::behind::Copying;
use super::super::bootstrap::Wanted;
use super::super::ssh::Hosts;
use super::super::{Failure, Source, Ssh, connect};
use super::Waits;

/// What of the scripted `ssh` hangs while the file `hangs` is there.
#[derive(Debug, Clone, Copy)]
enum Hangs {
    Options,
    Check,
    Script,
}

/// An `ssh` in `dir` that logs in, and whose host answers each script with
/// nothing spyc can use. It hangs in a program that it runs, as a wrapper of the
/// user's does, which notes its pid.
fn ssh(dir: &Path, hangs: Hangs) -> Ssh {
    let program = dir.join("ssh");
    let at = |here: Hangs| {
        let same = std::mem::discriminant(&here) == std::mem::discriminant(&hangs);
        if same { "may_hang; " } else { "" }
    };
    let script = format!(
        "#!/bin/sh\n\
         may_hang() {{ [ -e '{dir}/hangs' ] || return 0; \
         sh -c 'echo $$ >> \"$0\" || exit 1; exec sleep 300' '{dir}/hung'; exit 1; }}\n\
         case \"$*\" in\n\
         *' -V') {}exit 0;;\n\
         *'-O check'*) {}exit 0;;\n\
         *ControlMaster=yes*) c=\"$*\"; c=\"${{c#*ControlPath=}}\"; c=\"${{c%% *}}\"; \
         : > \"$c\" || exit 1; exec sleep 60;;\n\
         *) {}echo refused >&2; exit 1;;\nesac\n",
        at(Hangs::Options),
        at(Hangs::Check),
        at(Hangs::Script),
        dir = dir.display(),
    );
    crate::fork_lock::write_program(&program, script).unwrap();
    std::fs::write(dir.join("hangs"), "").unwrap();
    Ssh {
        program,
        ..Ssh::system(dir.join("ctl"))
    }
}

/// A connect to the host `box` on a thread of its own.
struct Connects {
    wanted: Arc<AtomicBool>,
    lands: mpsc::Receiver<Result<(), Failure>>,
}

impl Connects {
    fn begin(hosts: &Arc<Hosts>, ssh: &Ssh) -> Self {
        let wanted = Arc::new(AtomicBool::new(true));
        let (lands, landed) = mpsc::channel();
        let (hosts, ssh, still) = (Arc::clone(hosts), ssh.clone(), Arc::clone(&wanted));
        std::thread::spawn(move || {
            let _asking =
                spyc_jar::client::rest::while_wanted(move || still.load(Ordering::SeqCst));
            let none = |_| Err(Failure::Other("no build is wanted".into()));
            let _ = lands.send(connect(&hosts, &ssh, "box", "box", &none).map(|_| ()));
        });
        Self {
            wanted,
            lands: landed,
        }
    }

    fn lands(&self) -> Result<(), Failure> {
        let mut patience = crate::patience::Patience::new("the connect to end");
        loop {
            if let Ok(how) = self.lands.try_recv() {
                return how;
            }
            patience.tick(String::new);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The pid of each program that hung, once there is one.
fn hung(dir: &Path) -> Vec<i32> {
    let noted = || std::fs::read_to_string(dir.join("hung")).unwrap_or_default();
    crate::patience::until("an ssh to hang", Duration::from_millis(5), || {
        noted().ends_with('\n')
    });
    noted().lines().map(|pid| pid.parse().unwrap()).collect()
}

fn none_runs(pids: &[i32]) {
    for &pid in pids {
        // Killed by then, and yet to be reaped: its parent was too.
        crate::patience::until("what hung to end", Duration::from_millis(5), || {
            !crate::running::runs(pid)
        });
    }
}

/// The host is connected anew once nothing hangs: it gets as far as its answer.
fn goes_on(dir: &Path, hosts: &Arc<Hosts>, ssh: &Ssh) {
    std::fs::remove_file(dir.join("hangs")).unwrap();
    let how = Connects::begin(hosts, ssh).lands();
    let said = how.expect_err("no host answers so").to_string();
    assert_eq!(said, "can't tell what system the host runs (refused)");
}

/// A connect that nobody wants any more ends at once, whatever hung, and the
/// host can be tried again.
#[test]
fn a_connect_given_up_ends_what_hung() {
    for hangs in [Hangs::Options, Hangs::Check, Hangs::Script] {
        let dir = tempfile::tempdir().unwrap();
        let (hosts, ssh) = (Arc::new(Hosts::default()), ssh(dir.path(), hangs));
        let connects = Connects::begin(&hosts, &ssh);
        let pids = hung(dir.path());
        connects.wanted.store(false, Ordering::SeqCst);
        assert!(connects.lands().is_err(), "{hangs:?}");
        none_runs(&pids);
        goes_on(dir.path(), &hosts, &ssh);
    }
}

/// So does one to a host the user disconnects.
#[test]
fn a_disconnect_ends_what_hung() {
    for hangs in [Hangs::Options, Hangs::Check, Hangs::Script] {
        let dir = tempfile::tempdir().unwrap();
        let (hosts, ssh) = (Arc::new(Hosts::default()), ssh(dir.path(), hangs));
        let connects = Connects::begin(&hosts, &ssh);
        let pids = hung(dir.path());
        hosts.cut_off("box");
        hosts.end_cut_off("box");
        assert_eq!(connects.lands(), Err(Failure::CutOff), "{hangs:?}");
        none_runs(&pids);
        hosts.ask_for("box");
        goes_on(dir.path(), &hosts, &ssh);
    }
}

/// spyc waits no longer than the limit, and says what didn't answer.
#[test]
fn a_connect_that_hangs_ends_at_its_limit() {
    for (hangs, says) in [
        (
            Hangs::Options,
            "can't connect: ssh on this machine didn't answer within 5 s",
        ),
        (
            Hangs::Script,
            "the host didn't answer within 5 s while asking what it is",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let limit = Duration::from_secs(5);
        let mut waits = Waits::default();
        match hangs {
            Hangs::Options => waits.options = limit,
            _ => waits.answer = limit,
        }
        let ssh = Ssh {
            waits,
            ..ssh(dir.path(), hangs)
        };
        let hosts = Arc::new(Hosts::default());
        let how = Connects::begin(&hosts, &ssh).lands();
        assert_eq!(how.expect_err("nothing answered").to_string(), says);
        none_runs(&hung(dir.path()));
        // Not by a limit that a busy machine may reach.
        let ssh = Ssh {
            waits: Waits::default(),
            ..ssh
        };
        goes_on(dir.path(), &hosts, &ssh);
    }
}

/// What a copy of `spyc` comes to whose `ssh`, in `dir`, hangs before its first word,
/// while it is `wanted`.
fn copy_that_hangs(
    dir: &Path,
    ssh: Ssh,
    wanted: Arc<AtomicBool>,
) -> mpsc::Receiver<Result<(), Failure>> {
    let whole = dir.join("whole");
    std::fs::write(&whole, "a program").unwrap();
    let (lands, landed) = mpsc::channel();
    std::thread::spawn(move || {
        let hosts = Hosts::default();
        let master = hosts.master(&ssh, "box", "box").expect("a login");
        let _asking = spyc_jar::client::rest::while_wanted(move || wanted.load(Ordering::SeqCst));
        let to = Wanted {
            state: "/s".into(),
            store: "/s/jar-bin".into(),
            entry: "/s/jar-bin/e".into(),
            jar_sha256: String::new(),
            spyc_sha256: String::new(),
        };
        let source = Source::open(whole).expect("a program");
        let mut copy = Copying::begin(&master, &ssh, to, &source).expect("a copy");
        let begun = copy.begun();
        drop(copy);
        let _ = lands.send(begun);
    });
    landed
}

fn copy_ends(landed: &mpsc::Receiver<Result<(), Failure>>) -> Failure {
    let mut patience = crate::patience::Patience::new("the copy to end");
    loop {
        if let Ok(begun) = landed.try_recv() {
            return begun.expect_err("nothing answered");
        }
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A copy of `spyc` given up ends what its `ssh` runs, as any other step of a connect
/// does.
#[test]
fn a_copy_given_up_ends_what_its_ssh_runs() {
    let dir = tempfile::tempdir().unwrap();
    let wanted = Arc::new(AtomicBool::new(true));
    let ssh = ssh(dir.path(), Hangs::Script);
    let landed = copy_that_hangs(dir.path(), ssh, Arc::clone(&wanted));
    let pids = hung(dir.path());
    wanted.store(false, Ordering::SeqCst);
    copy_ends(&landed);
    none_runs(&pids);
}

/// One that gets no first word ends at the limit of any other question.
#[test]
fn a_copy_that_gets_no_word_ends_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = Ssh {
        waits: Waits {
            answer: Duration::from_secs(5),
            ..Waits::default()
        },
        ..ssh(dir.path(), Hangs::Script)
    };
    let landed = copy_that_hangs(dir.path(), ssh, Arc::new(AtomicBool::new(true)));
    let says = "the host didn't answer within 5 s while sending spyc";
    assert_eq!(copy_ends(&landed).to_string(), says);
    none_runs(&hung(dir.path()));
}

/// The step a tab shows says the longest that spyc waits for it.
#[test]
fn a_step_shown_has_the_limit_it_is_given_up_at() {
    let dir = tempfile::tempdir().unwrap();
    let (hosts, ssh) = (Arc::new(Hosts::default()), ssh(dir.path(), Hangs::Script));
    let connects = Connects::begin(&hosts, &ssh);
    hung(dir.path());
    let steps = hosts.steps("box").expect("nothing starts or ends one");
    let steps = steps.expect("a connection").so_far().steps;
    let asks = steps.last().expect("a step");
    assert_eq!(asks.what, "asking what it is");
    assert_eq!(asks.at_most, Some(ssh.waits.answer));
    connects.wanted.store(false, Ordering::SeqCst);
    assert!(connects.lands().is_err());
}
