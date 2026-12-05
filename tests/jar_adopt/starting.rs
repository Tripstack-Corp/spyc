//! A jar another running spyc is starting, and the look for jars no spyc
//! owns (#1781).

use super::*;
use crate::programs::{copy_program, write_program};

/// #1781: a spyc's one look for jars no spyc owns leaves alone a jar that
/// another running spyc has started and not yet taken: it is that spyc's
/// tab, and ending it from here would end a tab that spyc is opening. Once
/// that spyc has died, its jar is offered like any other, taken back, and
/// nothing is left saying a spyc is starting it.
#[test]
fn the_look_leaves_a_jar_another_running_spyc_is_starting() {
    let dirs = dirs();
    let bin = dirs.root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let built = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let spyc = bin.join("spyc");
    copy_program(built, &spyc).unwrap();
    // A `spyc-jar` that, once told, stops its parent (the spyc starting it)
    // and then starts the jar: the jar binds its socket while that spyc,
    // stopped, can't take it, so it stays a jar a running spyc is starting
    // for as long as the test needs. Its start goes through descriptor 3:
    // dash gives a command run in the background `/dev/null` for its input.
    let (told, stopped) = (
        dirs.root.path().join("stop-parent"),
        dirs.root.path().join("stopped"),
    );
    write_program(
        bin.join("spyc-jar"),
        format!(
            "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\nif [ -e '{told}' ]; then rm -f '{told}'; echo $PPID > '{stopped}'; kill -STOP $PPID; exec 3<&0; '{jar}' \"$@\" <&3 3<&- & wait $!; exit $?; fi\nexec '{jar}' \"$@\"\n",
            jar = built.with_file_name("spyc-jar").display(),
            told = told.display(),
            stopped = stopped.display(),
        ),
    )
    .unwrap();
    std::fs::write(&told, "").unwrap();
    let mut left = Leftovers(Vec::new());
    let starting = Spyc::start_from(&spyc, &dirs, &[]);
    left.0.push(starting.pid());
    eventually("the spyc stopped as its tab's jar starts", || {
        stopped.exists()
    });
    let jars = dirs.runtime.join("spyc").join("jars");
    let mut socket = None;
    eventually("its tab's jar listens, no spyc its owner", || {
        socket = sockets_under(&jars).pop();
        socket
            .as_deref()
            .and_then(|s| described(s, "owner"))
            .is_some_and(|o| o.starts_with("none"))
    });
    let socket = socket.unwrap();
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }

    // Another spyc, with no tab of its own, looks once.
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let logs = dirs.state.join("spyc");
    let looked = || -> bool {
        std::fs::read_dir(&logs)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
            .any(|e| {
                std::fs::read_to_string(e.path()).is_ok_and(|log| log.contains(LEFT_TO_ITS_STARTER))
            })
    };
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    other.eventually("the look, done", || other.shows("no spyc owns") || looked());
    assert!(
        !other.shows("no spyc owns"),
        "a spyc offered, as a jar no spyc owns, the jar a running spyc is starting"
    );
    assert!(
        include_str!("../../src/pane/jar/orphans.rs").contains(LEFT_TO_ITS_STARTER),
        "src/pane/jar/orphans.rs no longer logs {LEFT_TO_ITS_STARTER:?}: change both together"
    );
    other.crash();

    // The spyc starting it dies: its jar is offered at the next look, and
    // taken back.
    starting.crash();
    let next = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(next.pid());
    next.eventually("the offer", || next.shows("no spyc owns"));
    let owns = || described(&socket, "owner_pid") == Some(next.pid().to_string());
    next.answer(&logs, b"r", "jars:takingback", owns);
    next.eventually("the next spyc owns the jar", owns);
    let marks: Vec<_> = std::fs::read_dir(dirs.state.join("spyc").join("jar-tokens"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".starting"))
        .collect();
    assert!(marks.is_empty(), "a start is still marked: {marks:?}");
}

/// What a spyc's debug log says of a jar its look leaves to the running
/// spyc starting it.
const LEFT_TO_ITS_STARTER: &str = "which is starting it";

/// S2c: a tab's jar a `kill -9` of spyc left, which no `spyc -r` took back,
/// is offered at the next spyc's start; `r` takes it back, the same program
/// running, never started again.
#[test]
fn the_next_spyc_offers_a_jar_no_spyc_owns_and_takes_it_back() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let first = Spyc::start(&dirs, &[]);
    left.0.push(first.pid());
    eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    let program = noted(&dirs.pidfile)[0];
    left.0.push(program);
    eventually("the tab's output shows", || first.shows("ready-mark"));
    let socket = sockets_under(&dirs.runtime.join("spyc").join("jars"))
        .pop()
        .expect("the tab's jar");
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    eventually("the jar knows its tab", || {
        described(&socket, "is").as_deref() == Some("pane")
    });
    first.crash();

    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\n").unwrap();
    let second = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(second.pid());
    eventually("the offer", || second.shows("no spyc owns"));
    let owns = || described(&socket, "owner_pid") == Some(second.pid().to_string());
    second.answer(&dirs.state.join("spyc"), b"r", "jars:takingback", owns);
    second.eventually("the new spyc owns the jar", owns);
    assert!(alive(program), "the program was ended");
    assert_eq!(
        noted(&dirs.pidfile),
        [program],
        "the program was started again"
    );
}
