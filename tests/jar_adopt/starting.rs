//! Jars another running spyc holds, and the look for jars no spyc owns: one
//! it is starting (#1781), and one its saved session lists while it is
//! stopped (#1793).

use super::*;
use crate::fork_lock::{Fork, copy_program, write_program};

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
    // It marks the jar it took back until its own save lists it (#1793).
    next.eventually(
        "the next spyc's save lists the jar and takes the mark",
        || {
            !std::fs::read_dir(dirs.state.join("spyc").join("jar-tokens"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".starting"))
        },
    );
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

/// #1793: a running spyc stopped past its lease keeps the jars its saved
/// session lists. Another spyc's look shows each as held by that spyc, not
/// answering, and offers neither to restore it nor to discard it.
#[test]
fn the_look_shows_a_stopped_spycs_jar_as_held_by_it() {
    use rustix::process::{Pid, Signal, kill_process};
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let (first, _agent, socket) = spyc_with_a_jarred_tab(&dirs, &mut left);
    let tokens = dirs.state.join("spyc").join("jar-tokens");
    eventually("its start no longer marked", || {
        !std::fs::read_dir(&tokens)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".starting"))
    });
    let stopped = Pid::from_raw(first.pid()).unwrap();
    kill_process(stopped, Signal::STOP).unwrap();
    eventually("its jar's lease lapsed, no spyc its owner", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });

    // Another spyc, with no tab of its own, looks once.
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let other = Spyc::start(&dirs, &[]);
    left.0.push(other.pid());
    let held_by = format!("spyc {}", first.pid());
    let mut shown_held = false;
    other.eventually("the look, done", || {
        shown_held = other.shows(&held_by) && other.shows("not answering");
        shown_held || other.shows("no spyc owns")
    });
    assert!(
        !other.shows("no spyc owns"),
        "a spyc offered a stopped spyc's jar as one no spyc owns"
    );
    assert!(
        shown_held,
        "the look didn't show the jar as held by {held_by}, not answering"
    );
    assert!(described(&socket, "pid").is_some(), "the held jar ended");
    other.crash();
    kill_process(stopped, Signal::CONT).unwrap();
    first.crash();
}

/// #1793: a spyc stopped past its lease, then resumed, takes its tab back and
/// marks the jar as it does; its own save then lists the jar and takes the
/// mark, though nothing it saves changed. Stopped past its lease again, it
/// still holds the jar: another spyc's look shows the jar as held by it, not
/// answering, and never hides it as one that spyc is starting.
#[test]
fn a_jar_taken_back_then_stopped_again_is_shown_held_by_its_spyc() {
    use rustix::process::{Pid, Signal, kill_process};
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let (first, agent, socket) = spyc_with_a_jarred_tab(&dirs, &mut left);
    eventually("its start no longer marked", || !marked(&dirs));
    let lapsed = || described(&socket, "owner").is_some_and(|o| o.starts_with("none"));
    let stopped = Pid::from_raw(first.pid()).unwrap();
    kill_process(stopped, Signal::STOP).unwrap();
    eventually("its jar's lease lapsed, no spyc its owner", lapsed);

    // Resumed, it takes its tab back. Read while it is stopped: it saves as
    // soon as the take-back lands (#2539).
    let before = saved_files(&dirs);
    kill_process(stopped, Signal::CONT).unwrap();
    first.eventually("the resumed spyc owns its jar again", || {
        described(&socket, "owner_pid") == Some(first.pid().to_string())
    });
    first.eventually(
        "the take-back marked the jar, or a save since took the mark",
        || marked(&dirs) || saved_files(&dirs) != before,
    );
    first.eventually("a save lists the jar taken back and takes its mark", || {
        !marked(&dirs)
    });

    // Stopped past its lease again, another spyc looks once.
    kill_process(stopped, Signal::STOP).unwrap();
    eventually("its jar's lease lapsed again", lapsed);
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let other = Spyc::start(&dirs, &[]);
    left.0.push(other.pid());
    let held_by = format!("spyc {}", first.pid());
    let mut shown_held = false;
    other.eventually("the look, done", || {
        shown_held = other.shows(&held_by) && other.shows("not answering");
        shown_held || other.shows("no spyc owns")
    });
    assert!(
        !other.shows("no spyc owns"),
        "a spyc offered a jar its stopped spyc took back as one no spyc owns"
    );
    assert!(
        shown_held,
        "the look didn't show the jar taken back as held by {held_by}, not answering"
    );
    assert!(alive(agent), "the held jar's program ended");
    other.crash();
    kill_process(stopped, Signal::CONT).unwrap();
    first.crash();
}

/// #1793: a stopped spyc's saved session holds its jars only while that spyc
/// runs. Stopped past its lease, its jar is shown held by it; once it has
/// died, never resumed, the next spyc's look offers the jar as no spyc's, and
/// `r` takes it back, the same program, never started again.
#[test]
fn a_stopped_spyc_that_dies_leaves_its_jar_to_the_next_spycs_offer() {
    use rustix::process::{Pid, Signal, kill_process};
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let (first, agent, socket) = spyc_with_a_jarred_tab(&dirs, &mut left);
    eventually("its start no longer marked", || !marked(&dirs));
    kill_process(Pid::from_raw(first.pid()).unwrap(), Signal::STOP).unwrap();
    eventually("its jar's lease lapsed, no spyc its owner", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let held_by = format!("spyc {}", first.pid());
    let other = Spyc::start(&dirs, &[]);
    left.0.push(other.pid());
    let mut shown_held = false;
    other.eventually("the look while it is stopped", || {
        shown_held = other.shows(&held_by) && other.shows("not answering");
        shown_held || other.shows("no spyc owns")
    });
    assert!(
        shown_held,
        "premise: the jar is shown held by {held_by} while it is stopped"
    );
    other.crash();

    // It dies, never resumed: its saved session holds nothing now.
    first.crash();
    let next = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(next.pid());
    next.eventually("the look after it died", || {
        next.shows("no spyc owns") || next.shows("not answering")
    });
    assert!(
        next.shows("no spyc owns"),
        "a dead spyc's saved session kept its jar from the offer"
    );
    assert!(
        !next.shows(&held_by),
        "a dead spyc's jar was shown as held by it"
    );
    let owns = || described(&socket, "owner_pid") == Some(next.pid().to_string());
    next.answer(&dirs.state.join("spyc"), b"r", "jars:takingback", owns);
    next.eventually("the next spyc owns the jar", owns);
    assert!(alive(agent), "the program was ended");
    assert_eq!(
        noted(&dirs.pidfile),
        [agent],
        "the program was started again"
    );
}

/// SPYC-TRAP `jar-start-marked-first`: a spyc held just after its tab's jar
/// starts, the jar running and not yet taken (the `jar-spawned` pause
/// point), has marked the start already. Another spyc's look then leaves the
/// jar to it; a mark written after the jar starts would leave it offered. The
/// start's own save, which lists the jar, is held (`autosave`) until the look
/// is done: the mark alone keeps the jar here.
#[test]
fn a_look_while_a_start_is_held_past_its_jars_spawn_leaves_the_jar() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let pauses = pause_dir(&dirs, &["jar-spawned", "autosave"]);
    let (starting, socket, held) = held_past_its_jars_spawn(&dirs, &pauses, &mut left);
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    other.eventually("the look, done", || {
        other.shows("no spyc owns") || debug_says(&dirs, NONE_FOUND)
    });
    assert!(
        !other.shows("no spyc owns"),
        "a spyc offered, as a jar no spyc owns, the jar a held start runs"
    );
    other.crash();
    drop(held_at(&starting, &pauses, "autosave"));
    drop(held);
    starting.eventually("the held start's tab runs", || {
        described(&socket, "owner_pid") == Some(starting.pid().to_string())
    });
    starting.crash();
}

/// #2387, SPYC-TRAP `jar-start-marked-first`: a start held past its jar's
/// spawn (the `jar-spawned` pause point) while its spyc's first autosave,
/// held at the `autosave` pause point until then, runs. The save lists the
/// jar the start asked for, and the start's mark stays while that jar runs:
/// a save made mid-start names no program. Another spyc's look then leaves
/// the jar to the spyc starting it, and offers it neither to restore nor to
/// discard.
#[test]
fn a_look_after_a_held_starts_save_lists_its_jar_leaves_the_jar() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let pauses = pause_dir(&dirs, &["jar-spawned", "autosave"]);
    let (starting, socket, held) = held_past_its_jars_spawn(&dirs, &pauses, &mut left);
    drop(held_at(&starting, &pauses, "autosave"));
    starting.eventually("its save lists the held start's jar", || {
        saved_jar_sockets(&dirs.state)
            .iter()
            .any(|s| Path::new(s).file_name() == socket.file_name())
    });
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    other.eventually("the look, done", || {
        other.shows("no spyc owns") || debug_says(&dirs, LOOK_OFFERS)
    });
    assert!(
        include_str!("../../src/app/orphan_jars.rs")
            .contains(&format!("\"{LOOK_OFFERS} {{offered}}\"")),
        "src/app/orphan_jars.rs no longer logs {LOOK_OFFERS:?}: change both together"
    );
    assert!(
        debug_says(&dirs, &format!("{LOOK_OFFERS} 0")) && !other.shows("no spyc owns"),
        "a spyc offered, as a jar no spyc owns, the jar a held start runs, which a save \
         of its spyc's session lists:\n{}",
        debug_lines(&dirs, "orphan")
    );
    assert!(
        marked(&dirs),
        "a save made while the start was held took its mark, though its jar runs"
    );
    other.crash();
    drop(held);
    starting.eventually("the held start's tab runs", || {
        described(&socket, "owner_pid") == Some(starting.pid().to_string())
    });
    starting.crash();
}

/// What a spyc's debug log says at the end of its look: how many jars it
/// offers.
const LOOK_OFFERS: &str = "orphan jars: the look offers";

/// SPYC-TRAP `jar-look-reads-sessions-last`: a look held between its two
/// reads (the `orphans-between-reads` pause point) while the spyc starting a
/// jar takes it, saves it and stops past its lease. Having asked the jars
/// first, the look found the jar marked and leaves it; one that read the
/// sessions first would find it unmarked, listed nowhere, and offer it.
#[test]
fn a_look_held_between_its_reads_while_a_start_saves_and_stops_leaves_the_jar() {
    use rustix::process::{Pid, Signal, kill_process};
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let pauses = pause_dir(&dirs, &["jar-spawned", "autosave", "orphans-between-reads"]);
    // Its first save is held too: made before the look, it would list the
    // jar the look is to find unlisted.
    let (starting, socket, held) = held_past_its_jars_spawn(&dirs, &pauses, &mut left);
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let env = [
        ("SPYC_DEBUG", "1".as_ref()),
        ("SPYC_PAUSE", "orphans-between-reads".as_ref()),
        ("SPYC_PAUSE_DIR", pauses.as_os_str()),
    ];
    let other = Spyc::start_env(&dirs, &[], &env);
    left.0.push(other.pid());
    let look = held_at(&other, &pauses, "orphans-between-reads");

    // Meanwhile the start goes on: the spyc takes its jar, a save lists it
    // and takes the mark, and the spyc stops past its lease.
    drop(held_at(&starting, &pauses, "autosave"));
    drop(held);
    starting.eventually("a save lists the jar and takes its mark", || {
        described(&socket, "owner_pid") == Some(starting.pid().to_string()) && !marked(&dirs)
    });
    kill_process(Pid::from_raw(starting.pid()).unwrap(), Signal::STOP).unwrap();
    eventually("its jar's lease lapsed, no spyc its owner", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    drop(look);
    other.eventually("the look, done", || {
        other.shows("no spyc owns") || other.shows("not answering") || debug_says(&dirs, NONE_FOUND)
    });
    assert!(
        !other.shows("no spyc owns"),
        "a look held between its reads offered a running spyc's jar as one no spyc owns"
    );
    other.crash();
    kill_process(Pid::from_raw(starting.pid()).unwrap(), Signal::CONT).unwrap();
    starting.crash();
}

/// The owner's condition on spyc's pause points (#1793): `SPYC_PAUSE` and
/// `SPYC_PAUSE_DIR` are a spyc's own, passed on to nothing it starts. A spyc
/// started with both runs a tab whose program writes its environment to a
/// file, once in a jar and once without one: neither environment has them.
#[test]
fn a_spycs_pause_variables_reach_nothing_it_starts() {
    for jars in [true, false] {
        let dirs = dirs();
        let seen = dirs.root.path().join("env");
        std::fs::write(
            dirs.home.join(".spycrc.toml"),
            format!(
                "[pane]\njars = {jars}\ntabs = [\"sh -c 'env > {0}.new; mv {0}.new {0}; exec cat'\"]\n",
                seen.display()
            ),
        )
        .unwrap();
        let pauses = pause_dir(&dirs, &[]);
        let env = [
            ("SPYC_PAUSE", "jar-spawned,orphans-between-reads".as_ref()),
            ("SPYC_PAUSE_DIR", pauses.as_os_str()),
        ];
        let mut left = Leftovers(Vec::new());
        let spyc = Spyc::start_env(&dirs, &[], &env);
        left.0.push(spyc.pid());
        spyc.eventually("the tab's program writes its environment", || seen.exists());
        let got = std::fs::read_to_string(&seen).unwrap();
        assert!(
            got.lines().any(|l| l.starts_with("HOME=")),
            "premise: the program's environment is read: {got}"
        );
        for var in ["SPYC_PAUSE=", "SPYC_PAUSE_DIR="] {
            assert!(
                !got.lines().any(|l| l.starts_with(var)),
                "with jars = {jars}, spyc passed {var}… on to its tab's program: {got}"
            );
        }
        spyc.crash();
    }
}

/// The same condition for a `!` capture, and so for a task, which is a
/// capture sent to the background (`spawn_capture` starts both), and for the
/// jar that runs it (#1793). A spyc started with `SPYC_PAUSE` and
/// `SPYC_PAUSE_DIR` runs a capture that writes its environment, in a jar
/// and without one: the program's environment has neither, and on Linux
/// neither has the jar's own, read from `/proc`. Elsewhere the program's
/// stands for its jar's, which it inherits whole.
#[test]
fn a_spycs_pause_variables_reach_no_capture_and_no_jar() {
    for jars in [true, false] {
        let dirs = dirs();
        std::fs::write(
            dirs.home.join(".spycrc.toml"),
            format!("[pane]\njars = {jars}\n"),
        )
        .unwrap();
        let seen = dirs.root.path().join("env");
        let capture = format!("!env > {0}.new; mv {0}.new {0}; exec cat", seen.display());
        let pauses = pause_dir(&dirs, &[]);
        let env = [
            (
                "SPYC_PAUSE",
                "jar-spawned,orphans-between-reads,take-back-between-tries".as_ref(),
            ),
            ("SPYC_PAUSE_DIR", pauses.as_os_str()),
        ];
        let mut left = Leftovers(Vec::new());
        let spyc = Spyc::start_env(&dirs, &["-c", &capture], &env);
        left.0.push(spyc.pid());
        spyc.eventually("the capture's program writes its environment", || {
            seen.exists()
        });
        #[cfg(target_os = "linux")]
        if jars {
            let mut socket = None;
            spyc.eventually("the session records the capture's jar", || {
                socket = saved_task_socket(&dirs.state);
                socket.is_some()
            });
            let jar: i32 = socket
                .as_deref()
                .and_then(|s| described(s, "pid"))
                .and_then(|p| p.parse().ok())
                .expect("the capture's jar says its pid");
            left.0.push(jar);
            let environ = std::fs::read(format!("/proc/{jar}/environ")).unwrap();
            let vars: Vec<String> = environ
                .split(|b| *b == 0)
                .map(|v| String::from_utf8_lossy(v).into_owned())
                .collect();
            assert!(
                vars.iter().any(|v| v.starts_with("HOME=")),
                "premise: the jar's environment is read: {vars:?}"
            );
            for var in ["SPYC_PAUSE=", "SPYC_PAUSE_DIR="] {
                assert!(
                    !vars.iter().any(|v| v.starts_with(var)),
                    "spyc passed {var}… on to its capture's jar: {vars:?}"
                );
            }
        }
        let got = std::fs::read_to_string(&seen).unwrap();
        assert!(
            got.lines().any(|l| l.starts_with("HOME=")),
            "premise: the program's environment is read: {got}"
        );
        for var in ["SPYC_PAUSE=", "SPYC_PAUSE_DIR="] {
            assert!(
                !got.lines().any(|l| l.starts_with(var)),
                "with jars = {jars}, spyc passed {var}… on to its capture's program: {got}"
            );
        }
        spyc.crash();
    }
}

/// The same condition for a program spyc runs in the foreground, handing it
/// the terminal: the `$` subshell, as an editor is run (#1793). A spyc
/// started with `SPYC_PAUSE` and `SPYC_PAUSE_DIR` runs `$`, whose `$SHELL`
/// writes its environment: it has neither.
#[test]
fn a_spycs_pause_variables_reach_no_foreground_program() {
    let dirs = dirs();
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = false\n").unwrap();
    std::fs::write(dirs.project.join("listed-mark"), "").unwrap();
    let seen = dirs.root.path().join("env");
    let shell = dirs.root.path().join("shell");
    // Asked to run a command (`-c`), it is `sh`; bare, it is the subshell.
    write_program(
        &shell,
        format!(
            "#!/bin/sh\n[ $# -eq 0 ] || exec /bin/sh \"$@\"\nenv > {0}.new; mv {0}.new {0}\n",
            seen.display()
        ),
    )
    .unwrap();
    let pauses = pause_dir(&dirs, &[]);
    let env = [
        ("SHELL", shell.as_os_str()),
        (
            "SPYC_PAUSE",
            "jar-spawned,orphans-between-reads,take-back-between-tries".as_ref(),
        ),
        ("SPYC_PAUSE_DIR", pauses.as_os_str()),
    ];
    let mut left = Leftovers(Vec::new());
    let spyc = Spyc::start_env(&dirs, &[], &env);
    left.0.push(spyc.pid());
    spyc.eventually("the project listed", || spyc.shows("listed-mark"));
    spyc.type_keys(b"$");
    spyc.eventually("the subshell writes its environment", || seen.exists());
    let got = std::fs::read_to_string(&seen).unwrap();
    assert!(
        got.lines().any(|l| l == "SPYC_SUBSHELL=1"),
        "premise: the environment read is the subshell's: {got}"
    );
    for var in ["SPYC_PAUSE=", "SPYC_PAUSE_DIR="] {
        assert!(
            !got.lines().any(|l| l.starts_with(var)),
            "spyc passed {var}… on to its foreground program: {got}"
        );
    }
    spyc.crash();
}

/// The owner's run of the take-back's window (#1793): a try that fails lets
/// its jar go, and its mark with it, so between two tries (`LET_GO_POLL`)
/// the jar has no owner and no mark. The first try of a spyc that takes back
/// a jar it was offered goes unanswered, the jar held from taking any
/// connection (its `accepting` pause point), and the spyc is held between
/// that try and the next (`take-back-between-tries`). Another spyc looks
/// meanwhile, and takes the jar back if it is offered it. Then the held
/// spyc goes on. The window is acceptable only if exactly one spyc owns the
/// jar, its program was never started again, and the other spyc's screen
/// says what happened.
#[test]
fn a_take_back_held_between_its_tries_while_another_spyc_looks() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let BetweenTries {
        taking,
        socket,
        program,
        logs,
        between,
        ..
    } = held_between_tries(&dirs, &mut left, &[]);

    // Another spyc looks, the take-back held between its tries.
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    let held_by = format!("spyc {}", taking.pid());
    other.eventually("the other spyc's look", || {
        other.shows("no spyc owns") || other.shows(&held_by) || debug_says(&dirs, NONE_FOUND)
    });
    let offered = other.shows("no spyc owns");
    let owner = || described(&socket, "owner_pid");
    let (a, b) = (taking.pid().to_string(), other.pid().to_string());
    if offered {
        other.answer(&logs, b"r", "jars:takingback", || {
            owner().as_deref() == Some(b.as_str())
        });
        other.eventually("the other spyc's take-back", || {
            owner().as_deref() == Some(b.as_str()) || says(&other, &a)
        });
    }
    drop(between);
    taking.eventually("the held take-back's end", || {
        owner().as_deref() == Some(a.as_str()) || says(&taking, &b)
    });
    let owner = owner();
    eprintln!(
        "the window's run: the jar offered to the other spyc: {offered}; its owner_pid {owner:?} \
         (the held spyc {a}, the other {b})"
    );
    let screens = format!(
        "offered to the other spyc: {offered}\nthe held spyc's screen: {}\nthe other spyc's \
         screen: {}",
        squeezed(&String::from_utf8_lossy(&taking.seen.lock().unwrap())),
        squeezed(&String::from_utf8_lossy(&other.seen.lock().unwrap())),
    );
    assert!(
        owner.as_deref() == Some(a.as_str()) || owner.as_deref() == Some(b.as_str()),
        "neither spyc owns the jar (owner_pid {owner:?})\n{screens}"
    );
    assert!(alive(program), "the program was ended\n{screens}");
    assert_eq!(
        noted(&dirs.pidfile),
        [program],
        "the program was started again\n{screens}"
    );
    let told = if owner.as_deref() == Some(b.as_str()) {
        says(&taking, &b)
    } else if offered {
        says(&other, &a)
    } else {
        other.shows(&held_by)
    };
    assert!(
        told,
        "the spyc that doesn't own the jar (owner_pid {owner:?}) never said so\n{screens}"
    );
    other.crash();
    taking.crash();
}

/// The take-back's window before the spyc taking the jar back has saved
/// (#1793). Its saves list the tab's jar from the first on, so another
/// spyc's look can offer the jar only before that first save: a first try
/// that fails within the save's debounce of `r` leaves the window open then.
/// The spyc is held at that save (its `autosave` pause point) and between
/// its tries, and another spyc, offered the jar, takes it back. Then the held
/// spyc goes on. Exactly one spyc owns the jar, its program was never started
/// again, and the held spyc's screen says the other has it.
#[test]
fn another_spyc_takes_a_jar_whose_take_back_is_held_before_its_first_save() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let BetweenTries {
        taking,
        socket,
        program,
        logs,
        held,
        between,
    } = held_between_tries(&dirs, &mut left, &["autosave"]);
    let a = taking.pid().to_string();
    assert!(
        !saved_pids(&dirs.state).contains(&Some(i64::from(taking.pid()))),
        "premise: the spyc taking the jar back has saved no session: {:?}",
        saved_pids(&dirs.state)
    );

    // Another spyc looks, the take-back held between its tries and before
    // its first save.
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    let b = other.pid().to_string();
    let held_by = format!("spyc {a}");
    other.eventually("the other spyc's look", || {
        other.shows("no spyc owns") || other.shows(&held_by) || debug_says(&dirs, NONE_FOUND)
    });
    let offered = other.shows("no spyc owns");
    eprintln!("the window before the first save: the jar offered to the other spyc: {offered}");
    assert!(
        offered,
        "premise: the other spyc is offered the jar\nthe other spyc's screen: {}",
        squeezed(&String::from_utf8_lossy(&other.seen.lock().unwrap()))
    );
    let owner = || described(&socket, "owner_pid");
    other.answer(&logs, b"r", "jars:takingback", || {
        owner().as_deref() == Some(b.as_str())
    });
    other.eventually("the other spyc's take-back", || {
        owner().as_deref() == Some(b.as_str()) || says(&other, &a)
    });
    let took = owner();
    // The held spyc goes on: its next try, then its first save.
    drop(between);
    drop(held);
    taking.eventually("the held take-back's end", || {
        owner().as_deref() == Some(a.as_str()) || says(&taking, &b)
    });
    let owner = owner();
    eprintln!(
        "the window before the first save's run: the jar offered to the other spyc: {offered}; \
         its owner_pid {took:?} after the other's take-back, {owner:?} at the end (the held \
         spyc {a}, the other {b})"
    );
    let screens = format!(
        "the held spyc's screen: {}\nthe other spyc's screen: {}",
        squeezed(&String::from_utf8_lossy(&taking.seen.lock().unwrap())),
        squeezed(&String::from_utf8_lossy(&other.seen.lock().unwrap())),
    );
    assert!(
        owner.as_deref() == Some(a.as_str()) || owner.as_deref() == Some(b.as_str()),
        "neither spyc owns the jar (owner_pid {owner:?})\n{screens}"
    );
    assert!(alive(program), "the program was ended\n{screens}");
    assert_eq!(
        noted(&dirs.pidfile),
        [program],
        "the program was started again\n{screens}"
    );
    let told = if owner.as_deref() == Some(b.as_str()) {
        says(&taking, &b)
    } else {
        says(&other, &a)
    };
    assert!(
        told,
        "the spyc that doesn't own the jar (owner_pid {owner:?}) never said so\n{screens}"
    );
    other.crash();
    taking.crash();
}

/// #2037: a jar a running spyc's saved session lists is that spyc's unless
/// it answers that it doesn't hold it. The spyc here runs and answers: its
/// tab is taking the jar back, held between its tries
/// (`take-back-between-tries`), the jar with no owner and no mark, and its
/// save lists the jar. Another spyc's look asks it, hears that it holds the
/// jar, shows the jar held by it, never as not answering, and offers it
/// neither to restore nor to discard.
#[test]
fn the_look_leaves_a_jar_to_a_running_spyc_that_says_it_holds_it() {
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let BetweenTries {
        taking,
        socket,
        program,
        between,
        ..
    } = held_between_tries(&dirs, &mut left, &[]);
    taking.eventually("premise: its save lists the jar it is taking back", || {
        saved_by_naming(&dirs, taking.pid(), &socket)
    });
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    let held_by = format!("spyc {}", taking.pid());
    let label = format!("heldbyspyc{},lefttoit", taking.pid());
    let drawn = || squeezed(&String::from_utf8_lossy(&other.seen.lock().unwrap()));
    let mut shown_held = false;
    other.eventually("the other spyc's look", || {
        shown_held = other.shows(&held_by);
        let drawn = drawn();
        drawn.contains(&label)
            || drawn.contains("notanswering")
            || other.shows("no spyc owns")
            || debug_says(&dirs, NONE_FOUND)
    });
    let screens = format!(
        "the taking spyc's screen: {}\nthe other spyc's screen: {}",
        squeezed(&String::from_utf8_lossy(&taking.seen.lock().unwrap())),
        squeezed(&String::from_utf8_lossy(&other.seen.lock().unwrap())),
    );
    let silent = format!("orphans: spyc {} said nothing", taking.pid());
    assert!(
        !debug_says(&dirs, &silent),
        "premise: the taking spyc answered the look\n{screens}"
    );
    assert!(
        !other.shows("no spyc owns"),
        "a spyc offered a jar the running spyc whose session lists it said it holds\n{screens}"
    );
    assert!(
        shown_held,
        "the look didn't show the jar as held by {held_by}\n{screens}"
    );
    assert!(
        drawn().contains(&label) && !drawn().contains("notanswering"),
        "the look showed the jar the spyc said it holds as held by {held_by}, not answering\n\
         {screens}"
    );
    assert!(
        described(&socket, "owner").is_some_and(|o| o.starts_with("none")),
        "premise: the jar still has no owner, its take-back held"
    );
    assert!(alive(program), "the held jar's program ended");
    drop(between);
    other.crash();
    taking.crash();
}

/// Whether a session the spyc `pid` saved under `dirs` names the jar at
/// `socket`, by its name.
fn saved_by_naming(dirs: &Dirs, pid: i32, socket: &Path) -> bool {
    let name = socket.file_name().unwrap().to_string_lossy().into_owned();
    saved_session_files(&dirs.state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .any(|v| v["pid"].as_i64() == Some(i64::from(pid)) && v.to_string().contains(&name))
}

/// A spyc on `dirs` with a tab whose jar is new since `before`, once its
/// save lists that jar and no start of it is still marked: the jar's socket.
fn new_jar_of(spyc: &Spyc, dirs: &Dirs, before: &[PathBuf], left: &mut Leftovers) -> PathBuf {
    let jars = dirs.runtime.join("spyc").join("jars");
    let pid = spyc.pid().to_string();
    let mut socket = None;
    spyc.eventually("its tab's jar, owned by it", || {
        socket = sockets_under(&jars).into_iter().find(|s| {
            !before.contains(s) && described(s, "owner_pid").as_deref() == Some(pid.as_str())
        });
        socket.is_some()
    });
    let socket = socket.unwrap();
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    spyc.eventually("its save lists the jar, no mark left", || {
        saved_by_naming(dirs, spyc.pid(), &socket) && !marked(dirs)
    });
    socket
}

/// #2037: a jar two running spycs' saved sessions list is given up only once
/// each says it doesn't hold it. The spyc whose tab holds the jar is stopped
/// past its lease, so it answers nothing; the other runs and answers that
/// the jar isn't its, its save newer, so it is asked first. The look shows
/// the jar held by the stopped spyc and offers it neither to restore nor to
/// discard.
#[test]
fn a_jar_one_listing_spyc_gives_up_stays_held_by_another_that_doesnt_answer() {
    use rustix::process::{Pid, Signal, kill_process};
    let dirs = dirs();
    let mut left = Leftovers(Vec::new());
    let jars = dirs.runtime.join("spyc").join("jars");
    let holder = Spyc::start(&dirs, &[]);
    left.0.push(holder.pid());
    let socket = new_jar_of(&holder, &dirs, &[], &mut left);
    kill_process(Pid::from_raw(holder.pid()).unwrap(), Signal::STOP).unwrap();
    eventually("the holder's lease lapsed", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    // A second spyc, running and answering, whose newer save is made to list
    // the holder's jar in place of its own tab's.
    let before = sockets_under(&jars);
    let lister = Spyc::start(&dirs, &[]);
    left.0.push(lister.pid());
    let own = new_jar_of(&lister, &dirs, &before, &mut left);
    let (own, holders) = (
        own.to_string_lossy().into_owned(),
        socket.to_string_lossy().into_owned(),
    );
    let mut edited = 0;
    for path in saved_session_files(&dirs.state) {
        let text = std::fs::read_to_string(&path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        if v["pid"].as_i64() == Some(i64::from(lister.pid())) && text.contains(&own) {
            std::fs::write(&path, text.replace(&own, &holders)).unwrap();
            edited += 1;
        }
    }
    assert_eq!(edited, 1, "premise: the second spyc's one save edited");
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let other = Spyc::start_env(&dirs, &[], &[("SPYC_DEBUG", "1".as_ref())]);
    left.0.push(other.pid());
    other.eventually("the look", || {
        debug_says(&dirs, "orphan jars: the look offers")
    });
    assert!(
        saved_by_naming(&dirs, lister.pid(), &socket),
        "premise: the second spyc's save still lists the jar"
    );
    let offered = other.shows("no spyc owns");
    let held = debug_says(&dirs, &format!("held by spyc {}", holder.pid()));
    assert!(
        !offered && held,
        "a jar the stopped spyc's tab holds was offered because another spyc listing it said it \
         doesn't hold it (offered {offered}, held by the stopped spyc {held})"
    );
    other.crash();
    lister.crash();
    kill_process(Pid::from_raw(holder.pid()).unwrap(), Signal::CONT).unwrap();
    holder.crash();
}

/// A take-back held between its tries (#1793): a tab's jar a crashed spyc
/// left, and a spyc offered it taking it back, its first try unanswered (the
/// jar held from taking any connection, its `accepting` pause point) and the
/// spyc held before its next (`take-back-between-tries`), the jar answering
/// again with no owner and no mark. The taking spyc is held first at each of
/// spyc's pause points in `first`, in turn, as it reaches them after `r`.
struct BetweenTries {
    taking: Spyc,
    socket: PathBuf,
    program: i32,
    logs: PathBuf,
    /// The holds at `first`'s points.
    held: Vec<spyc_jar::pause::Gate>,
    between: spyc_jar::pause::Gate,
}

fn held_between_tries(dirs: &Dirs, left: &mut Leftovers, first: &[&str]) -> BetweenTries {
    use std::io::Write as _;
    // The jar takes the jar's pause variables from the spyc that starts it.
    // Its FIFO is made only once the test wants the jar held.
    let jar_pauses = dirs.root.path().join("jar-pauses");
    std::fs::create_dir(&jar_pauses).unwrap();
    let starter = Spyc::start_env(
        dirs,
        &[],
        &[
            ("SPYC_JAR_PAUSE", "accepting".as_ref()),
            ("SPYC_JAR_PAUSE_DIR", jar_pauses.as_os_str()),
        ],
    );
    left.0.push(starter.pid());
    starter.eventually("the tab's program starts", || {
        !noted(&dirs.pidfile).is_empty()
    });
    let program = noted(&dirs.pidfile)[0];
    left.0.push(program);
    let socket = sockets_under(&dirs.runtime.join("spyc").join("jars"))
        .pop()
        .expect("the tab's jar");
    if let Some(jar) = described(&socket, "pid").and_then(|p| p.parse().ok()) {
        left.0.push(jar);
    }
    starter.eventually("the jar knows its tab", || {
        described(&socket, "is").as_deref() == Some("pane")
    });
    starter.eventually("its start no longer marked", || !marked(dirs));
    starter.crash();
    eventually("no spyc its jar's owner", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });

    // A spyc is offered the jar and takes it back. The jar takes no
    // connection from now until the test lets it, so the first try goes
    // unanswered, and the spyc is held before its next.
    std::fs::write(dirs.home.join(".spycrc.toml"), "[pane]\njars = true\n").unwrap();
    let logs = dirs.state.join("spyc");
    let mut points = first.to_vec();
    points.push("take-back-between-tries");
    let pauses = pause_dir(dirs, &points);
    let asked = points.join(",");
    let taking = Spyc::start_env(
        dirs,
        &[],
        &[
            ("SPYC_DEBUG", "1".as_ref()),
            ("SPYC_PAUSE", asked.as_ref()),
            ("SPYC_PAUSE_DIR", pauses.as_os_str()),
        ],
    );
    left.0.push(taking.pid());
    taking.eventually("the offer", || taking.shows("no spyc owns"));
    let accepting = jar_pauses.join("accepting");
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(&accepting)
        .fork_status()
        .unwrap();
    assert!(made.success(), "mkfifo accepting");
    taking.answer(&logs, b"r", "jars:takingback", || false);
    let held = first
        .iter()
        .map(|name| held_at(&taking, &pauses, name))
        .collect();
    let between = held_at(&taking, &pauses, "take-back-between-tries");
    // The jar takes connections again, each as it comes.
    {
        let mut fifo = std::fs::OpenOptions::new()
            .write(true)
            .open(&accepting)
            .unwrap();
        std::fs::remove_file(&accepting).unwrap();
        fifo.write_all(b"!").unwrap();
    }
    eventually("the jar answers, no spyc its owner", || {
        described(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    assert!(
        !marked(dirs),
        "premise: the jar is unmarked between the tries"
    );
    BetweenTries {
        taking,
        socket,
        program,
        logs,
        held,
        between,
    }
}

/// Whether `spyc`'s screen says another spyc, by `pid`, has its tab's jar
/// (`take::owned_elsewhere`).
fn says(spyc: &Spyc, pid: &str) -> bool {
    squeezed(&String::from_utf8_lossy(&spyc.seen.lock().unwrap()))
        .contains(&format!("anotherspyc(pid{pid})"))
}

/// What a spyc's debug log says when its look found no jar no spyc owns.
const NONE_FOUND: &str = "orphans: none found";

/// A spyc on `dirs` held at the `jar-spawned` pause point (FIFOs in
/// `pauses`) as its tab's jar starts, once that jar listens with no owner:
/// the spyc, the jar's socket, and the hold, whose drop lets the spyc go on.
/// Its first save stops at `autosave`, so it lists the jar and takes the
/// start's mark only once the test lets it.
fn held_past_its_jars_spawn(
    dirs: &Dirs,
    pauses: &Path,
    left: &mut Leftovers,
) -> (Spyc, PathBuf, spyc_jar::pause::Gate) {
    let env = [
        ("SPYC_PAUSE", "jar-spawned,autosave".as_ref()),
        ("SPYC_PAUSE_DIR", pauses.as_os_str()),
    ];
    let starting = Spyc::start_env(dirs, &[], &env);
    left.0.push(starting.pid());
    let held = held_at(&starting, pauses, "jar-spawned");
    let jars = dirs.runtime.join("spyc").join("jars");
    let mut socket = None;
    starting.eventually("its tab's jar listens, no spyc its owner", || {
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
    (starting, socket, held)
}

/// A directory under `dirs` with a FIFO for each pause point in `names`.
fn pause_dir(dirs: &Dirs, names: &[&str]) -> PathBuf {
    let dir = dirs.root.path().join("pauses");
    std::fs::create_dir_all(&dir).unwrap();
    for name in names {
        let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(dir.join(name))
            .fork_status()
            .unwrap();
        assert!(made.success(), "mkfifo {name}");
    }
    dir
}

/// Wait until `spyc` stops at the pause point `name`: the test's open of its
/// FIFO to write returns once spyc has opened it to read. Dropping the file
/// lets spyc go on.
fn held_at(spyc: &Spyc, pauses: &Path, name: &str) -> spyc_jar::pause::Gate {
    let fifo = pauses.join(name);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(spyc_jar::pause::Gate::open(&fifo));
    });
    let mut held = None;
    spyc.eventually(&format!("spyc held at {name}"), || {
        held = rx.try_recv().ok();
        held.is_some()
    });
    held.unwrap().unwrap()
}

/// Whether a spyc's debug log under `dirs` says `needle`.
fn debug_says(dirs: &Dirs, needle: &str) -> bool {
    std::fs::read_dir(dirs.state.join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .any(|e| std::fs::read_to_string(e.path()).is_ok_and(|l| l.contains(needle)))
}

/// The lines of the debug logs under `dirs` that hold `needle`.
fn debug_lines(dirs: &Dirs, needle: &str) -> String {
    std::fs::read_dir(dirs.state.join("spyc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("spyc-debug-"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .flat_map(|log| {
            log.lines()
                .filter(|l| l.contains(needle))
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether any jar's start or take-back is marked under `dirs`.
fn marked(dirs: &Dirs) -> bool {
    std::fs::read_dir(dirs.state.join("spyc").join("jar-tokens"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".starting"))
}

/// Each saved session file as a save leaves it: a save writes a new file in
/// the old one's place.
fn saved_files(dirs: &Dirs) -> Vec<(u64, Option<std::time::SystemTime>)> {
    use std::os::unix::fs::MetadataExt;
    saved_session_files(&dirs.state)
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok())
        .map(|m| (m.ino(), m.modified().ok()))
        .collect()
}
