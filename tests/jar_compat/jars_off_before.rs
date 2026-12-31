//! A released spyc whose config has `[pane] jars = false`, which 3.0 obeyed
//! and this build doesn't (#1612): its tabs run in no jar. An upgrade to this
//! build never ends one unsaid, and its session comes back here in jars, no
//! program started unasked. The released spyc is `SPYC_OLD_BIN`; a release that
//! obeys the line no more says so, and with none named there is nothing to
//! ask.

use std::path::{Path, PathBuf};

use super::released_spyc::{Dirs, Leftovers, Spyc, alive, this_spyc};
use super::{OLD_BIN, OLD_SPYC};
use crate::fork_lock::copy_program;

/// The released spyc, with its `spyc-jar`, installed in a folder of the
/// test's, and running with jars off: its tab's program runs `rest`. `None`
/// where no released spyc is named, or it obeys the line no more.
struct Before {
    dirs: Dirs,
    installed: PathBuf,
    spyc: Spyc,
    program: i32,
    left: Leftovers,
}

/// Put `spyc` and its `jar` at `installed`, as an install does: new files
/// under the names.
fn install((spyc, jar): (&Path, &Path), installed: &Path) {
    let beside = installed.with_file_name("spyc-jar");
    for (from, to) in [(spyc, installed), (jar, beside.as_path())] {
        let new = to.with_extension("new");
        copy_program(from, &new).expect("a copy");
        std::fs::rename(&new, to).expect("the install");
    }
}

fn with_jars_off(rest: &str) -> Option<Before> {
    let Some(old) = std::env::var_os(OLD_SPYC).map(PathBuf::from) else {
        eprintln!("not run: {OLD_SPYC} names no released spyc");
        return None;
    };
    let old_jar =
        std::env::var_os(OLD_BIN).map_or_else(|| old.with_file_name("spyc-jar"), PathBuf::from);
    let dirs = Dirs::running(rest);
    let config = dirs.home.join(".spycrc.toml");
    let on = std::fs::read_to_string(&config).expect("the config");
    let off = on.replacen("[pane]\n", "[pane]\njars = false\n", 1);
    assert_ne!(on, off, "premise: the config has a [pane]");
    std::fs::write(&config, off).expect("the config");
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).expect("a directory");
    let installed = bin.join("spyc");
    install((&old, &old_jar), &installed);
    let mut left = Leftovers::default();
    let spyc = Spyc::start(&installed, &dirs, &[]);
    left.0.push(spyc.pid());
    let program = dirs.program();
    left.0.push(program);
    spyc.eventually("the tab's output shows", || spyc.shows("ready-mark"));
    if !dirs.jars().is_empty() {
        spyc.eventually("it says that jars = false does nothing", || {
            spyc.shows("nothing:")
        });
        eprintln!("not run: {} obeys the line no more", old.display());
        return None;
    }
    Some(Before {
        dirs,
        installed,
        spyc,
        program,
        left,
    })
}

impl Before {
    /// `spyc -r` of this build, Enter typed until its restore has `done`.
    fn restored(&mut self, what: &str, done: impl Fn(&Spyc, &Dirs) -> bool) -> Spyc {
        let back = Spyc::start(&this_spyc(), &self.dirs, &["-r"]);
        self.left.0.push(back.pid());
        let mut looks = 0;
        back.eventually(what, || {
            if looks % 40 == 0 && !back.shows("restored") {
                back.type_keys(b"\r");
            }
            looks += 1;
            done(&back, &self.dirs)
        });
        self.left.0.extend(self.dirs.started());
        back
    }
}

/// `:upgrade` to this build is refused, naming the tab, and its program runs
/// on. Quit, the session comes back here: the quit's save doesn't say that it
/// ended the program, a command, so its tab is ended (#2788), and `^a R` starts it
/// once more, in a jar.
#[test]
fn an_upgrade_ends_no_tab_without_a_jar_and_the_session_comes_back_in_jars() {
    let Some(mut before) = with_jars_off("printf ready-mark; exec cat") else {
        return;
    };
    let jar = Path::new(env!("CARGO_BIN_EXE_spyc-jar"));
    install((&this_spyc(), jar), &before.installed);
    before.spyc.type_keys(b":upgrade\r");
    let program = before.program;
    (before.spyc).eventually("the upgrade is refused, or ends the program", || {
        before.spyc.shows("outside a jar") || !alive(program)
    });
    assert!(alive(program), "the upgrade ended the tab's program unsaid");
    assert!(!before.spyc.exited(), "the upgrade went");

    before.spyc.type_keys(b":q\r");
    before
        .spyc
        .eventually("it asks", || before.spyc.shows("[y/N]"));
    before.spyc.type_keys(b"y");
    let mut gone = false;
    super::patience::until("the quit", super::released_spyc::POLL, || {
        gone = gone || before.spyc.exited();
        gone && !alive(program)
    });
    let back = before.restored("the tab ended, or its program started", |back, dirs| {
        back.screen().contains("── exit unknown ") || dirs.started().len() > 1
    });
    assert_eq!(before.dirs.started().len(), 1, "it was run again unasked");
    back.type_keys(b"\x01R");
    back.eventually("^a R starts it", || before.dirs.started().len() > 1);
    before.left.0.extend(before.dirs.started());
    back.eventually("its tab is in a jar", || before.dirs.jars().len() == 1);
    assert_eq!(before.dirs.started().len(), 2, "it started twice");
    back.crash();
}

/// Its spyc killed, the program ignores the hangup and runs on. The session
/// comes back here with nothing started beside it, giving the `kill` that ends
/// it.
#[test]
fn a_program_left_by_a_crash_without_jars_is_never_started_beside() {
    let Some(mut before) = with_jars_off("trap \\\"\\\" HUP; printf ready-mark; exec sleep 600")
    else {
        return;
    };
    let program = before.program;
    before.dirs.saved_with(program);
    super::released_spyc::kill(before.spyc.pid());
    super::patience::until("the kill", super::released_spyc::POLL, || {
        before.spyc.exited()
    });
    assert!(alive(program), "premise: the program runs on");
    let kill = format!("kill {program}");
    let back = before.restored(
        "the tab gives the kill, or starts a program",
        |back, dirs| back.shows(&kill) || dirs.started().len() > 1,
    );
    assert_eq!(before.dirs.started(), [program], "one started beside it");
    back.crash();
}
