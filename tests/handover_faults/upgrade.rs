//! `:upgrade` from a spyc that `^d` moved into its session's own jar: the
//! binary installed is replaced by a stand-in that says how it ran, and the
//! upgrade runs it knowing none of this spyc's flags and given no knob; or
//! by this build itself, which names itself to its jars after the upgrade
//! as the image before it did, and waits for its own jar.

use super::*;

/// A spyc moved into its session's own jar by `^d`, the binary installed
/// then replaced by the stand-in `stand_in` writes (given the path to write
/// it at and the file it is to say how it ran in) and asked its version once,
/// and `:upgrade` typed on an attached terminal: what the stand-in said, the
/// pid of the spyc in the session's jar, and on Linux that spyc's arguments
/// before the upgrade.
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
    a.type_keys(b"\x04\x04");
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
    // macOS checks a new executable on its first run, a script as well as a
    // binary, and a loaded Mac makes that check slow: paid here, outside the
    // waits (#2095).
    let first = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output()
        .expect("run the stand-in");
    assert!(
        first.status.success() && !said.exists(),
        "premise: the stand-in says its version and notes nothing: {first:?}"
    );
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

/// `:upgrade` in place hands the new binary no knob, in its environment or as
/// an argument (#1793). The binary installed may be a build that doesn't take
/// knobs, a release build or a debug build from before #1793, which keeps
/// every knob it is handed in its environment and passes it on to everything
/// it starts, `claude mcp` among it. Every spyc here is started with every
/// knob, which the spyc in the session's jar holds as hidden arguments; the
/// stand-in writes each argument it was run with, then its environment, for
/// the upgrade's run and not for the one that asked its version.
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

/// This build's spyc and spyc-jar copied to `dir` under the test's root: the
/// spyc there.
pub fn copied_to(world: &World, dir: &str) -> PathBuf {
    let bin = world.root.join(dir);
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    installed
}

/// A spyc started from an install of its own with its tabs, moved into its
/// session's own jar by `^d`: the spyc installed, the session's socket and
/// the tabs' jars.
pub fn moved_into_its_jar(world: &World) -> (PathBuf, PathBuf, Vec<PathBuf>) {
    let installed = copied_to(world, "bin");
    let (socket, jars) = moved_from(world, &installed);
    (installed, socket, jars)
}

/// The spyc at `installed` started with its tabs and moved into its session's
/// own jar by `^d`, the tabs taken back there: the session's socket and the
/// tabs' jars.
fn moved_from(world: &World, installed: &Path) -> (PathBuf, Vec<PathBuf>) {
    let (mut a, jars) = plain(world, installed, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(world, &[(a.pid(), jars)]);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    let socket = world.sessions().remove(0);
    // spyc notes the binary it runs from in `App::new` and takes its tabs
    // back after: an install made before the note would be what it notes.
    wait_owned(world, &jars, answered_pid(&socket, "program_pid"));
    (socket, jars)
}

/// How many spycs have started as pid `own`, in whichever session's log: a
/// second is an upgrade's image.
pub fn images(world: &World, own: i32) -> usize {
    let started = format!("started, pid {own}");
    (std::fs::read_dir(world.state().join("spyc/events")).into_iter())
        .flatten()
        .flatten()
        .filter_map(|log| std::fs::read_to_string(log.path()).ok())
        .map(|log| log.matches(started.as_str()).count())
        .sum()
}

/// A newer install: another file at the path spyc runs from.
pub fn newer_install(installed: &Path) {
    let file = std::fs::File::open(installed).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
}

/// Wait for the spyc `own`, upgraded in the session's jar at `socket`, to
/// note that it started again, in whichever session's log: one that gave its
/// jar up runs as another session. Whether that jar's socket and lock file
/// were there as it had.
pub fn upgraded_there(world: &World, socket: &Path, own: i32, terminal: &Terminal) -> bool {
    eventually(
        "the upgraded spyc starts",
        || images(world, own) >= 2,
        || terminal.text(),
    );
    socket.exists() && spyc_jar::lock::path(socket).exists()
}

/// #2615: a spyc installed while the session's spyc starts, before it has
/// read anything of its own, is one `:upgrade` goes to, and the spyc it goes
/// to is offered no other: it runs the one installed.
#[test]
fn an_install_as_the_sessions_spyc_starts_is_found_once() {
    let _turn = Turn::take();
    let (world, starting) = World::pausing_spyc_later("app.new");
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    let (mut a, jars) = plain(&world, &installed, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(&world, &[(a.pid(), jars)]);
    make_fifo(&starting);
    a.type_keys(b"\x04\x04");
    let held = detach_window::hold(&starting, "the session's spyc starts");
    let new = bin.join("spyc.new");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &new).unwrap();
    std::fs::rename(&new, &installed).unwrap();
    // The upgrade's image comes by there too.
    std::fs::remove_file(&starting).unwrap();
    drop(held);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    let jars: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &jars, own);
    let starts = world.starts();

    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    // As `spyc attach` does: a jar lets go of a terminal it hears nothing from
    // for 10 s, and a loaded Mac can take longer over a new binary's first run.
    let pings = terminal.tx.clone();
    std::thread::spawn(move || {
        while pings.send(&Msg::Ping { n: 0 }).is_ok() {
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    let none = "no newer spyc is installed";
    terminal.type_keys(b":upgrade\r");
    eventually(
        "an answer to :upgrade",
        || images(&world, own) > 1 || terminal.text().contains(none),
        || terminal.text(),
    );
    assert_eq!(
        images(&world, own),
        2,
        "the spyc installed as this one started wasn't found: {}",
        terminal.text()
    );
    wait_owned(&world, &jars, own);
    terminal.type_keys(b":upgrade\r");
    eventually(
        "an answer to the second :upgrade",
        || images(&world, own) > 2 || terminal.text().contains(none),
        || terminal.text(),
    );
    assert_eq!(images(&world, own), 2, "the same spyc was offered again");
    assert_eq!(world.starts(), starts, "a tab's program started again");
}

/// A spyc names itself to its jars as `PID#INSTANCE@HOST`, and `:upgrade` in
/// place, which keeps the pid, keeps the instance too: the image it `exec`s
/// names itself to the jars it takes back in the word the one before it gave,
/// so a jar whose last connection from the earlier image lingers is never
/// taken for another spyc's.
#[test]
fn an_upgrade_in_place_keeps_the_owners_word() {
    let _turn = Turn::take();
    let world = World::new();
    let (installed, socket, jars) = moved_into_its_jar(&world);
    let own = answered_pid(&socket, "program_pid");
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
    newer_install(&installed);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    upgraded_there(&world, &socket, own, &terminal);
    drop(terminal);
    let after = words_once_owned(&world, &jars, own);
    assert!(
        after.iter().all(|w| *w == word),
        "the upgraded spyc, pid {own} still, named itself otherwise: {after:?}, not {word:?}"
    );
}

/// #2513: a cleaner of the runtime directory takes the session jar's socket
/// and its lock file both, and its spyc is upgraded before the jar next looks
/// and puts them back. The image the upgrade `exec`s waits for its jar, which
/// is its parent, however long that takes, and goes on once it is there,
/// rather than run as a plain spyc beside the session its jar holds. It says
/// it started only then, so with the jar's files there, and starts no program
/// again.
#[test]
fn an_upgrade_whose_jars_files_are_gone_waits_for_its_jar() {
    let _turn = Turn::take();
    let mut world = World::new();
    // Past the 20 s the link once gave up at, and well short of its minute.
    world
        .knobs
        .push(("SPYC_JAR_SOCKET_CHECK_MS", "40000".into()));
    let (installed, socket, jars) = moved_into_its_jar(&world);
    let own = answered_pid(&socket, "program_pid");
    wait_owned(&world, &jars, own);
    newer_install(&installed);
    let starts = world.starts();
    // The jar puts its socket back as it looks, so its next look is a whole
    // while on.
    std::fs::remove_file(&socket).unwrap();
    eventually(
        "the jar looks, and binds its socket again",
        || socket.exists(),
        String::new,
    );
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    std::fs::remove_file(&socket).unwrap();
    std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
    terminal.type_keys(b":upgrade\r");
    assert!(
        upgraded_there(&world, &socket, own, &terminal),
        "the upgraded spyc didn't wait for its jar: it started with the jar's files gone; {}",
        terminal.text()
    );
    drop(terminal);
    wait_owned(&world, &jars, own);
    assert_eq!(world.starts(), starts, "a tab's program started again");
}

/// #2502: `:upgrade` in place leaves the full screen and says what spyc goes
/// to, there while the new spyc starts, which can take seconds on a first run.
#[test]
fn an_upgrade_in_place_says_so_until_the_new_spyc_draws() {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("upgrade.exec");
    let (installed, socket, jars) = moved_into_its_jar(&world);
    let own = answered_pid(&socket, "program_pid");
    wait_owned(&world, &jars, own);
    newer_install(&installed);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    let gate = detach_window::hold(&go, "the upgrade stands before its new spyc runs");
    let on_its_own_screen = || {
        let text = terminal.text();
        let left = text.rfind("\x1b[?1049l").map(|at| text[at..].to_string());
        left.unwrap_or_default()
    };
    eventually(
        "the full screen left",
        || !on_its_own_screen().is_empty(),
        || terminal.text(),
    );
    // What spyc wrote before it stood there may still be on its way here.
    let mut looks = 0;
    let said = format!("[upgrading to the spyc at {}", installed.display());
    while !on_its_own_screen().contains(&said) {
        looks += 1;
        assert!(
            looks < 100,
            "nothing says the upgrade goes on: {:?}",
            on_its_own_screen()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(gate);
    upgraded_there(&world, &socket, own, &terminal);
    eventually(
        "the new spyc draws",
        || {
            let text = terminal.text();
            (text.rfind(ALT_SCREEN)).is_some_and(|at| text[at..].contains("alpha-files.txt"))
        },
        || terminal.text(),
    );
}
/// `:upgrade` typed in the session at `socket` finds the spyc installed since
/// its spyc started and moves to it, its tabs running on.
fn upgrades(world: &World, socket: &Path, jars: &[PathBuf]) {
    let own = answered_pid(socket, "program_pid");
    wait_owned(world, jars, own);
    let starts = world.starts();
    let terminal = Terminal::attach(world, socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    terminal.type_keys(b":upgrade\r");
    let refused = std::cell::Cell::new(false);
    let logs = world.state().join("spyc/events");
    let started = format!("started, pid {own}");
    eventually(
        "the session's spyc upgrades, or says it can't",
        || {
            let noted: String = std::fs::read_dir(&logs)
                .unwrap()
                .filter_map(|log| std::fs::read_to_string(log.ok()?.path()).ok())
                .collect();
            refused.set(noted.contains("no newer spyc is installed"));
            refused.get() || noted.matches(started.as_str()).count() >= 2
        },
        || terminal.text(),
    );
    assert!(
        !refused.get(),
        ":upgrade found no newer spyc: {}",
        terminal.text()
    );
    drop(terminal);
    wait_owned(world, jars, own);
    assert_eq!(world.starts(), starts, "a tab's program started again");
}

/// #2365: spyc started through a link into a versioned folder, as Homebrew
/// installs it. The next version gets a folder of its own and the link moves
/// to it, the old folder left as it was.
#[test]
fn an_upgrade_follows_the_link_spyc_was_started_by() {
    let _turn = Turn::take();
    let world = World::new();
    copied_to(&world, "2.4.0");
    copied_to(&world, "3.0.0");
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let point_at = |version: &str| {
        for name in ["spyc", "spyc-jar"] {
            let new = bin.join(format!("{name}.new"));
            std::os::unix::fs::symlink(format!("../{version}/{name}"), &new).unwrap();
            std::fs::rename(&new, bin.join(name)).unwrap();
        }
    };
    point_at("2.4.0");
    let (socket, jars) = moved_from(&world, &bin.join("spyc"));
    point_at("3.0.0");
    upgrades(&world, &socket, &jars);
}

/// #2365: an install that moves the running spyc aside before it writes the
/// new one at the path.
#[test]
fn an_upgrade_finds_a_spyc_installed_with_the_old_one_moved_aside() {
    let _turn = Turn::take();
    let world = World::new();
    let (installed, socket, jars) = moved_into_its_jar(&world);
    std::fs::rename(&installed, installed.with_file_name("spyc.old")).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    upgrades(&world, &socket, &jars);
}
