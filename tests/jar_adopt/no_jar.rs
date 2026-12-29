//! A tab where no `spyc-jar` can be used, or its jar has no place (#1612): it
//! says why and what to do, its program never runs outside a jar, and `^a R`
//! starts it in one once that is mended.

use std::os::unix::fs::PermissionsExt;

use super::*;

/// A way for a tab to have no jar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// No `spyc-jar` beside spyc.
    Missing,
    /// One that says it is another build.
    AnotherBuild,
    /// One this user may neither read nor run.
    NotAllowed,
    /// A runtime directory in one that isn't there.
    NoRuntimeDir,
}

impl Way {
    /// Why, and what to do, as the tab says them.
    const fn said(self) -> [&'static str; 2] {
        const INSTALL: &str = "Checkspyc'sinstallation";
        match self {
            Self::Missing => ["thereisno", INSTALL],
            Self::AnotherBuild => ["isanotherbuild", INSTALL],
            Self::NotAllowed => ["can'trun", INSTALL],
            Self::NoRuntimeDir => ["can'tbemade", "set$XDG_RUNTIME_DIRtoadirectoryofyours"],
        }
    }
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn says_why_and_starts_once_mended(way: Way) {
    let dirs = dirs();
    // Linked, so macOS doesn't scan a new copy of spyc on its first run.
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (spyc, jar) = (bin.path().join("spyc"), bin.path().join("spyc-jar"));
    if std::fs::hard_link(env!("CARGO_BIN_EXE_spyc"), &spyc).is_err() {
        copy_program(env!("CARGO_BIN_EXE_spyc"), &spyc).unwrap();
    }
    let install = || copy_program(env!("CARGO_BIN_EXE_spyc-jar"), &jar).unwrap();
    let runtime = match way {
        Way::NoRuntimeDir => dirs.root.path().join("gone"),
        _ => dirs.runtime.clone(),
    };
    match way {
        Way::Missing => {}
        Way::AnotherBuild => {
            fork_lock::write_program(&jar, "#!/bin/sh\necho feedc0ffee\necho 2020-01-01\n")
                .unwrap();
        }
        Way::NotAllowed => {
            install();
            set_mode(&jar, 0o000);
        }
        Way::NoRuntimeDir => {
            install();
        }
    }
    let mut left = Leftovers(Vec::new());
    let env = [("XDG_RUNTIME_DIR", runtime.as_os_str())];
    let a = Spyc::start_from_env(&spyc, &dirs, &[], &env);
    left.0.push(a.pid());
    let shows =
        |what: &str| squeezed(&String::from_utf8_lossy(&a.seen.lock().unwrap())).contains(what);
    a.eventually("the tab says that it didn't start, and why", || {
        shows("[notstarted]") && way.said().into_iter().all(shows)
    });
    assert!(shows("^aRstartsitagain"), "{way:?}: it names no key");
    assert!(
        !shows("withoutjars"),
        "{way:?}: it offers a tab outside a jar"
    );
    assert!(noted(&dirs.pidfile).is_empty(), "{way:?}: a program ran");

    match way {
        Way::Missing => {
            install();
        }
        Way::AnotherBuild => {
            std::fs::remove_file(&jar).unwrap();
            install();
        }
        Way::NotAllowed => set_mode(&jar, 0o755),
        Way::NoRuntimeDir => {
            std::fs::create_dir(&runtime).unwrap();
            set_mode(&runtime, 0o700);
        }
    }
    a.type_keys(b"\x01R");
    a.eventually("^a R starts the tab's program", || {
        !noted(&dirs.pidfile).is_empty()
    });
    left.0.extend(noted(&dirs.pidfile));
    let jars = sockets_under(&runtime.join("spyc").join("jars"));
    assert_eq!(jars.len(), 1, "{way:?}: its program runs outside a jar");
    assert_eq!(noted(&dirs.pidfile).len(), 1, "{way:?}: it ran twice");
    a.crash();
}

#[test]
fn with_no_spyc_jar_a_tab_says_why_and_starts_once_it_is_there() {
    says_why_and_starts_once_mended(Way::Missing);
}

#[test]
fn with_another_builds_spyc_jar_a_tab_says_why_and_starts_once_it_is_ours() {
    says_why_and_starts_once_mended(Way::AnotherBuild);
}

#[test]
fn with_a_spyc_jar_that_may_not_run_a_tab_says_why_and_starts_once_it_may() {
    says_why_and_starts_once_mended(Way::NotAllowed);
}

#[test]
fn with_no_runtime_directory_a_tab_says_why_and_starts_once_there_is_one() {
    says_why_and_starts_once_mended(Way::NoRuntimeDir);
}

/// spyc's own copy of `spyc-jar` gone while spyc runs, as when its state
/// directory is cleaned: the next tab's start makes it again.
#[test]
fn a_tab_opened_once_spycs_copy_of_spyc_jar_has_gone_starts() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let a = Spyc::start(&dirs, &[]);
    left.0.push(a.pid());
    a.eventually("the first tab's program runs", || a.shows("ready-mark"));
    left.0.extend(noted(&dirs.pidfile));
    let copies = dirs.state.join("spyc").join("jar-bin");
    std::fs::remove_dir_all(&copies).expect("premise: spyc keeps its copy there");
    let ran = dirs.root.path().join("ran");
    let from = a.printed();
    a.type_keys(format!("\x01c\x15sh -c 'echo $$ > {}; exec cat'\r", ran.display()).as_bytes());
    let failed = || {
        let seen = String::from_utf8_lossy(&a.seen.lock().unwrap()[from..]).into_owned();
        squeezed(&seen).contains("[notstarted]")
    };
    a.eventually("the tab to start, or say that it didn't", || {
        !noted(&ran).is_empty() || failed()
    });
    left.0.extend(noted(&ran));
    assert!(!noted(&ran).is_empty(), "the tab didn't start");
    a.crash();
}

/// The way a tab shows that its start failed: `says` in it, and nothing run.
fn says_and_runs_nothing(a: &Spyc, dirs: &Dirs, says: &[&str]) {
    let shows =
        |what: &str| squeezed(&String::from_utf8_lossy(&a.seen.lock().unwrap())).contains(what);
    a.eventually(
        "the tab says that it didn't start, why and what to do",
        || shows("[notstarted]") && says.iter().all(|what| shows(what)),
    );
    assert!(noted(&dirs.pidfile).is_empty(), "a program ran");
}

/// A disk with no room, here a limit of 0 bytes on what spyc and its children
/// write to any file: spyc's own log can't be written either, and the tab
/// still hears that it has no jar.
#[test]
fn with_no_room_on_disk_a_tab_says_why() {
    let dirs = dirs();
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let full = bin.path().join("spyc");
    write_program(
        &full,
        format!(
            "#!/bin/sh\ntrap '' XFSZ\nulimit -f 0\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_spyc")
        ),
    )
    .unwrap();
    let mut left = Leftovers(Vec::new());
    let a = Spyc::start_from(&full, &dirs, &[]);
    left.0.push(a.pid());
    says_and_runs_nothing(&a, &dirs, &["Filetoolarge", "Freesome"]);
    a.crash();
}

/// Where no token can be kept, the tab says what to do, not only what failed.
#[test]
fn with_no_token_to_be_kept_a_tab_says_what_to_do_and_starts_once_mended() {
    // Root writes in any directory.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let dirs = dirs();
    let spycs = dirs.state.join("spyc");
    let tokens = spycs.join("jar-tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    set_mode(&spycs, 0o700);
    set_mode(&tokens, 0o500);
    let mut left = Leftovers(Vec::new());
    let a = Spyc::start(&dirs, &[]);
    left.0.push(a.pid());
    says_and_runs_nothing(&a, &dirs, &["Permissiondenied", "set$XDG_STATE_HOME"]);
    set_mode(&tokens, 0o700);
    a.type_keys(b"\x01R");
    a.eventually("^a R starts the tab's program", || {
        !noted(&dirs.pidfile).is_empty()
    });
    left.0.extend(noted(&dirs.pidfile));
    assert_eq!(noted(&dirs.pidfile).len(), 1, "it ran twice");
    a.crash();
}
