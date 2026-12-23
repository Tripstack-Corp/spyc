//! `:upgrade` from a spyc that `^d` moved into its session's own jar: the
//! binary installed is replaced by a stand-in that says how it ran, and the
//! upgrade runs it knowing none of this spyc's flags and given no knob; or
//! by this build itself, which names itself to its jars after the upgrade
//! as the image before it did.

use super::*;

/// A spyc moved into its session's own jar by `^d`, the binary installed
/// then replaced by the stand-in `stand_in` writes (given the path to write
/// it at and the file it is to say how it ran in), and `:upgrade` typed on
/// an attached terminal: what the stand-in said, the pid of the spyc in the
/// session's jar, and on Linux that spyc's arguments before the upgrade.
/// It returns once the stand-in and the session's jar have both ended.
fn upgraded_to(
    world: &World,
    stand_in: impl FnOnce(&Path, &Path),
) -> (String, i32, Option<Vec<String>>) {
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let (mut a, jars) = plain(world, &installed, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = pid_of(&socket, "program_pid").expect("a spyc in the session's jar");
    let jar = pid_of(&socket, "pid").expect("the session's jar");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(world, &jars, own);
    let argv = arguments_of(own);
    let said = world.root.join("stand-in.said");
    let new = bin.join("spyc.new");
    stand_in(&new, &said);
    std::fs::rename(&new, &installed).unwrap();
    let terminal = Terminal::attach(world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    eventually("the stand-in runs", || said.exists(), || terminal.text());
    eventually(
        "the stand-in says how it ran",
        || std::fs::read_to_string(&said).is_ok_and(|s| s.ends_with('\n')),
        String::new,
    );
    let ran = std::fs::read_to_string(&said).unwrap();
    // The stand-in ends once it has said, and the session's jar ends with
    // it, but a debug jar's end gap (`SPYC_JAR_END_GAP`, one of
    // `World::with_every_knob`'s) holds that end, its socket already gone,
    // until its next socket check a minute on: `World`'s drop finds no
    // socket to end it by. So the jar is ended here as that drop ends one,
    // and the test goes on only once neither process is left.
    drop(terminal);
    let gone = |pid: i32| test_jars::started_at(pid.unsigned_abs()).is_none();
    eventually("the stand-in ends", || gone(own), || format!("pid {own}"));
    if let Some(p) = rustix::process::Pid::from_raw(jar) {
        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    }
    eventually(
        "the session's jar ends",
        || gone(jar),
        || format!("pid {jar}"),
    );
    (ran, own, argv)
}

/// Process `pid`'s arguments, read from `/proc`: `None` where there is none.
fn arguments_of(pid: i32) -> Option<Vec<String>> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut words = Vec::new();
    for w in cmdline.split(|c| *c == 0) {
        words.push(String::from_utf8_lossy(w).into_owned());
    }
    Some(words)
}

/// `:upgrade` in place runs the newer spyc with no argument an older one
/// would refuse: the binary installed may be any build, and a build that
/// exits on an argument it doesn't know ends the session it was to take on.
/// The stand-in installed here takes `-r` and nothing else, as a build that
/// knows none of this one's own flags would, and says what it was run with
/// and whether it was told it is the upgrade's image. Asked its version
/// first, it answers as any spyc does, and that run isn't the one judged.
#[test]
fn an_upgrade_runs_a_spyc_that_knows_none_of_this_ones_flags() {
    let _turn = Turn::take();
    let world = World::new();
    let (ran, own, _) = upgraded_to(&world, |path, said| {
        write_program(path, test_programs::spyc_refusing_all_but_restore(said)).unwrap();
    });
    assert!(
        ran.starts_with("ran "),
        "the upgrade ran the stand-in with an argument an older spyc refuses: {ran:?}"
    );
    assert_eq!(
        ran,
        format!("ran {own} told {own}\n"),
        "the stand-in wasn't told it is the upgrade's image"
    );
}

/// `:upgrade` in place hands the new binary no knob, in its environment or
/// as an argument (the owner's ruling on #1793). The binary installed may
/// be a build that doesn't take knobs, a release build or a debug build from
/// before #1793, which keeps every knob it is handed in its environment and
/// passes it on to everything it starts: a release spyc handed four knobs
/// passed all four on to `claude mcp` (rref45's finding 4.1). Every spyc
/// here is started with every knob, which the spyc in the session's jar
/// holds as hidden arguments; the stand-in writes each argument it was run
/// with, then its environment, for the upgrade's run and not for the one
/// that asked its version.
#[cfg(debug_assertions)]
#[test]
fn an_upgrade_hands_the_new_binary_no_knob() {
    let _turn = Turn::take();
    let world = World::with_every_knob();
    let (said, _, argv) = upgraded_to(&world, |path, said| {
        write_program(
            path,
            format!(
                "{version}\
                 printf 'arg %s\\n' \"$@\" > {said}.new\n\
                 env >> {said}.new\n\
                 mv {said}.new {said}\n",
                version = test_programs::SAYS_ITS_VERSION,
                said = said.display()
            ),
        )
        .unwrap();
    });
    if let Some(argv) = argv {
        let missing: Vec<&str> = (spyc_jar::knobs::NAMES.iter().copied())
            .filter(|k| {
                let hidden = format!("--spyc-debug-knob={k}=");
                !argv.iter().any(|a| a.starts_with(&hidden))
            })
            .collect();
        assert!(
            missing.is_empty(),
            "premise: the spyc in the session's jar holds every knob, but not {missing:?}: {argv:?}"
        );
    }
    assert!(
        said.lines().any(|l| l.starts_with("HOME=")),
        "premise: the stand-in's environment is read: {said}"
    );
    let hidden: Vec<&str> = said
        .lines()
        .filter(|l| l.starts_with("arg --spyc-debug-knob"))
        .collect();
    assert!(
        hidden.is_empty(),
        "the upgrade handed the new binary knobs as arguments: {hidden:?}"
    );
    let knobs: Vec<&str> = said
        .lines()
        .filter(|l| (spyc_jar::knobs::NAMES.iter()).any(|k| l.starts_with(&format!("{k}="))))
        .collect();
    assert!(
        knobs.is_empty(),
        "the upgrade handed the new binary knobs in its environment: {knobs:?}"
    );
}

/// What each of `jars` gives as its owner's word (`owner_spyc`) once spyc
/// `owner` owns them all and has named itself to each.
fn words_once_owned(world: &World, jars: &[PathBuf], owner: i32) -> Vec<String> {
    let words = std::cell::RefCell::new(Vec::new());
    eventually(
        &format!("spyc {owner} names itself to {jars:?}"),
        || {
            let now: Vec<String> = jars
                .iter()
                .filter(|s| pid_of(s, "owner_pid") == Some(owner))
                .filter_map(|s| described(s, "owner_spyc").filter(|w| !w.is_empty()))
                .collect();
            let all = now.len() == jars.len();
            *words.borrow_mut() = now;
            all
        },
        || format!("words {:?}; jars now {:?}", words.borrow(), world.jars()),
    );
    words.into_inner()
}

/// Owner ruling 77 (B6): a spyc names itself to its jars as
/// `PID#INSTANCE@HOST`, and `:upgrade` in place, which keeps the pid,
/// keeps the instance too: the image it `exec`s names itself to the jars it
/// takes back in the word the one before it gave, so a jar whose last
/// connection from the earlier image lingers is never taken for another
/// spyc's.
#[test]
fn an_upgrade_in_place_keeps_the_owners_word() {
    let _turn = Turn::take();
    let world = World::new();
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let (mut a, jars) = plain(&world, &installed, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let words = words_once_owned(&world, &jars, own);
    let word = words[0].clone();
    assert!(
        words.iter().all(|w| *w == word),
        "one spyc, one word: {words:?}"
    );
    let named = word
        .split_once('@')
        .and_then(|(named, host)| Some((named.split_once('#')?, host)));
    assert!(
        named.is_some_and(|((pid, instance), host)| {
            pid == own.to_string()
                && !instance.is_empty()
                && instance.chars().all(|c| c.is_ascii_hexdigit())
                && !host.is_empty()
        }),
        "the owner's word is `PID#INSTANCE@HOST`, its pid {own}'s: {word:?}"
    );
    // A newer install: another file at the path spyc runs from.
    let file = std::fs::File::open(&installed).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let log = world.state().join(format!("spyc/events/{name}.log"));
    let started = format!("started, pid {own}");
    eventually(
        "the upgraded spyc starts in the session's jar",
        || {
            std::fs::read_to_string(&log)
                .is_ok_and(|text| text.matches(started.as_str()).count() >= 2)
        },
        || terminal.text(),
    );
    drop(terminal);
    let after = words_once_owned(&world, &jars, own);
    assert!(
        after.iter().all(|w| *w == word),
        "the upgraded spyc, pid {own} still, named itself otherwise: {after:?}, not {word:?}"
    );
}
