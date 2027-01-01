//! A handover starts nothing for a tab whose program has ended: a finished
//! `make deploy` never goes out twice for a `^d`, an `:upgrade`, a
//! `:detach project` or an `:attach`. The tab comes back ended, and `^a R`
//! starts it. `spyc -r` after a quit, and a closed project opened again, leave a
//! tab that had ended before that ended too (#2788).

use super::*;

/// What each tab's program adds its name to as it starts.
fn ran_file(world: &World) -> PathBuf {
    world.root.join("ran")
}

/// The FIFO the programs that wait to end read a line from.
fn go_file(world: &World) -> PathBuf {
    world.root.join("go")
}

/// How often the program `name` has started.
fn runs(world: &World, name: &str) -> usize {
    std::fs::read_to_string(ran_file(world))
        .unwrap_or_default()
        .lines()
        .filter(|l| *l == name)
        .count()
}

/// How often each program has started.
fn every_run(world: &World) -> BTreeMap<String, usize> {
    let ran = std::fs::read_to_string(ran_file(world)).unwrap_or_default();
    ran.lines().fold(BTreeMap::new(), |mut runs, name| {
        *runs.entry(name.to_string()).or_default() += 1;
        runs
    })
}

/// A tab's command: a program that adds `name` to the file, then does `then`.
fn noting(world: &World, name: &str, then: &str) -> String {
    let ran = ran_file(world);
    format!("sh -c 'echo {name} >> {}; {then}'", ran.display())
}

/// [`noting`], doing `then` once the test says go ([`go`]).
fn waiting(world: &World, name: &str, then: &str) -> String {
    let go = go_file(world);
    if !go.exists() {
        make_fifo(&go);
    }
    noting(world, name, &format!("read go < {}; {then}", go.display()))
}

/// Let the programs that wait end, once they read: the FIFO holds a line for
/// each while what this returns is open.
#[must_use]
fn go(world: &World) -> std::fs::File {
    use std::io::Write as _;
    let mut open = std::fs::File::options();
    let mut fifo = open.read(true).write(true).open(go_file(world)).unwrap();
    fifo.write_all(b"\n\n\n\n").unwrap();
    fifo
}

/// A home whose spyc opens `tabs`, each in a jar.
fn home_with(world: &World, name: &str, tabs: &[String]) -> PathBuf {
    let home = world.home(name, 0);
    let tabs: Vec<String> = tabs.iter().map(|t| format!("\"{t}\"")).collect();
    std::fs::write(
        home.join(".spycrc.toml"),
        format!("[pane]\ntabs = [{}]\n", tabs.join(", ")),
    )
    .unwrap();
    home
}

/// Put the keys in the files, with `^a k`, on the terminal that has `seen`
/// what its spyc drew. spyc drops a `k` that comes within 60 ms of `^a k`, so
/// type one into a prompt until it is drawn: what is typed next arrives whole.
pub fn to_files(seen: &Mutex<Vec<u8>>, type_keys: impl Fn(&[u8])) {
    let from = seen.lock().unwrap().len();
    let drawn = || starting_tab::drawn_since(seen, from);
    type_keys(b"\x01k:");
    eventually(
        "a prompt draws a k typed after ^a k",
        || {
            type_keys(b"k");
            drawn().contains("k_")
        },
        drawn,
    );
    type_keys(b"\x03");
}

/// Wait for `names`, one a tab, to have started once each, their tabs landed,
/// and for spyc `pid` to have seen `ended` of the tabs end.
fn started_and_ended(world: &World, pid: i32, names: &[&str], ended: usize) {
    eventually(
        "each program has started, and spyc has seen those end that do",
        || names.iter().all(|n| runs(world, n) == 1) && ends_seen(world, pid) >= ended,
        || format!("{:?}\n{:?}", every_run(world), noted_by(world, pid)),
    );
    // A `^d` waits while a tab's jar is still starting.
    came_back(world, pid, names.len());
}

/// How many of its tabs spyc `pid` has seen end.
fn ends_seen(world: &World, pid: i32) -> usize {
    let noted = noted_by(world, pid);
    noted.iter().filter(|l| l.contains("tab ended: ")).count()
}

/// What the session spyc `pid` saved says of each of its tabs' programs.
fn states_saved_by(world: &World, pid: i32) -> Vec<String> {
    (tabs_saved_by(world, pid).iter())
        .map(|t| t["program_state"].as_str().unwrap_or("none").to_string())
        .collect()
}

/// The pids of the jars of the tabs spyc `pid` has saved.
fn jars_saved_by(world: &World, pid: i32) -> Vec<i32> {
    (tabs_saved_by(world, pid).iter())
        .filter_map(|t| i32::try_from(t["jar_process"]["pid"].as_i64()?).ok())
        .collect()
}

/// Whether `path` is a session whose save has ended: one under way is a
/// `.tmp` beside it, which a crash of its spyc would leave unread.
pub fn is_a_saved_session(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "json")
}

/// The tabs spyc `pid` has saved, in every project.
fn tabs_saved_by(world: &World, pid: i32) -> Vec<serde_json::Value> {
    let sessions = std::fs::read_dir(world.state().join("spyc/sessions"));
    (sessions.into_iter().flatten().flatten())
        .filter(|e| is_a_saved_session(&e.path()))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|v| v["pid"].as_i64() == Some(i64::from(pid)))
        .flat_map(|v| v["projects"].as_array().cloned().unwrap_or_default())
        .flat_map(|p| p["tabs"].as_array().cloned().unwrap_or_default())
        .collect()
}

/// Wait for spyc `pid` to have saved a session of `tabs` tabs, none of them
/// starting: whatever it was to start has started. A tab still being taken back
/// is saved as running too, so each that runs is that spyc's own by now.
fn came_back(world: &World, pid: i32, tabs: usize) {
    let own = |tab: &serde_json::Value| {
        let jar = tab["jar_socket"].as_str().map(Path::new);
        jar.is_some_and(|jar| pid_of(jar, "owner_pid") == Some(pid))
    };
    eventually(
        &format!("spyc {pid} has its {tabs} tabs back, none starting"),
        || {
            let saved = tabs_saved_by(world, pid);
            let (running, rest): (Vec<_>, Vec<_>) =
                (saved.iter()).partition(|t| t["program_state"] == "running");
            saved.len() == tabs
                && rest.iter().all(|t| t["program_state"] == "ended")
                && ready::tabs_landed(world, pid) >= running.len()
                && running.into_iter().all(own)
        },
        || {
            let (states, noted) = (states_saved_by(world, pid), noted_by(world, pid));
            format!("{states:?}; {:?}\n{noted:?}", every_run(world))
        },
    );
}

/// The one session's socket and its spyc, once its jar runs it.
fn the_session(world: &World, a: &Spyc) -> (PathBuf, i32) {
    eventually(
        "the session's own jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || a.tail(),
    );
    let socket = world.sessions().remove(0);
    let own = answered_pid(&socket, "program_pid");
    (socket, own)
}

/// A spyc from this build in `alpha` that opens `tabs`, `vars` set.
fn opened(world: &World, tabs: &[String], vars: &[(&str, &str)]) -> Spyc {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let home = home_with(world, "ha", tabs);
    let alpha = world.project("alpha");
    Spyc::start_with(world, spyc, (&home, &alpha), &[], vars)
}

/// Three programs that end by themselves, each its own way, a shell that does,
/// and one that runs on: their tabs' commands, and their names.
fn ends_by_itself(world: &World) -> (Vec<String>, [&'static str; 5]) {
    std::fs::write(
        world.root.join("shell-rc"),
        format!("echo shell >> {}; exit 0\n", ran_file(world).display()),
    )
    .unwrap();
    let tabs = vec![
        noting(world, "zero", "exit 0"),
        noting(world, "three", "exit 3"),
        noting(world, "killed", "kill -9 $$"),
        "/bin/sh".to_string(),
        noting(world, "live", "exec cat"),
    ];
    (tabs, ["zero", "three", "killed", "shell", "live"])
}

/// The divider as `text` leaves it on spyc's screen, and what the other rows
/// say, their spaces gone.
pub fn divider_and_rest(text: &str) -> (String, String) {
    let screen = screen::shown(text, (30, 120));
    let (tabs, rest): (Vec<&str>, Vec<&str>) = screen.lines().partition(|row| row.contains("─[1]"));
    (tabs.concat(), squeezed(&rest.concat()))
}

/// Wait until the divider marks `n` tabs with `mark`: `?` for one restored
/// ended, `✕` for one whose program was seen to end.
fn marked(n: usize, mark: char, text: impl Fn() -> String) {
    eventually(
        &format!("the {n} ended tabs say so"),
        || {
            let (divider, _) = divider_and_rest(&text());
            divider.matches(&format!("]{mark}")).count() == n
        },
        &text,
    );
}

/// Wait until the divider has the end of the tab in view, in `words`.
fn ended_as(words: &str, text: impl Fn() -> String) {
    eventually(
        &format!("the tab in view says {words}"),
        || {
            divider_and_rest(&text())
                .0
                .contains(&format!("── {words} "))
        },
        &text,
    );
}

/// The first `^d` brings back a tab whose program has ended, however it did,
/// as ended, and starts nothing: not a shell's nor a finished `!` capture's
/// either. The program that runs is the one that ran. `^a R` starts the ended
/// one in view, and only that one.
#[test]
fn a_ctrl_d_starts_no_ended_tab_again() {
    let _turn = Turn::take();
    let world = World::new();
    let (tabs, names) = ends_by_itself(&world);
    let rc = world.root.join("shell-rc");
    let mut a = opened(&world, &tabs, &[("ENV", rc.to_str().unwrap())]);
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &names, 4);
    to_files(&a.seen, |keys| a.type_keys(keys));
    let from = a.seen.lock().unwrap().len();
    // It runs on once it has written: until it ends, a `q` is typed to it.
    let ran = ran_file(&world);
    a.type_keys(format!("!echo bang >> {}; sleep 1\r", ran.display()).as_bytes());
    eventually(
        "the capture's pager says it has ended",
        || starting_tab::drawn_since(&a.seen, from).contains("EOF—exit0"),
        || a.tail(),
    );
    let from = a.seen.lock().unwrap().len();
    a.type_keys(b"q");
    eventually(
        "the pager closes",
        || starting_tab::drawn_since(&a.seen, from).contains("alpha-files.txt"),
        || a.tail(),
    );
    // One still there as spyc leaves is offered to the next spyc, in a pop-up
    // that takes the keys below.
    eventually(
        "the capture's jar goes",
        || world.jars().len() == 1,
        || a.tail(),
    );
    let before = every_run(&world);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let (socket, own) = the_session(&world, &a);
    came_back(&world, own, tabs.len());
    assert_eq!(every_run(&world), before, "^d started a tab again");
    let terminal = Terminal::attach(&world, &socket);
    marked(4, '?', || terminal.text());
    terminal.type_keys(b"\x011");
    ended_as("exit unknown", || terminal.text());
    eventually(
        "an ended tab says what ^a R does",
        || {
            let (_, rest) = divider_and_rest(&terminal.text());
            rest.contains(&squeezed("^a R starts it"))
        },
        || terminal.text(),
    );
    terminal.type_keys(b"\x01R");
    eventually(
        "^a R starts the tab in view",
        || runs(&world, "zero") == 2,
        || terminal.text(),
    );
    came_back(&world, own, tabs.len());
    let mut after = before;
    after.insert("zero".into(), 2);
    assert_eq!(every_run(&world), after, "^a R started that tab alone");
    no_check_fired(&world, "after the ^d");
}

/// `:upgrade` in the session's own jar starts no tab whose program ended
/// there with no one attached.
#[test]
fn an_upgrade_in_place_starts_no_ended_tab_again() {
    let _turn = Turn::take();
    let world = World::new();
    let installed = upgrade::copied_to(&world, "bin");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let tabs = [
        waiting(&world, "zero", "exit 0"),
        waiting(&world, "three", "exit 3"),
        noting(&world, "live", "exec cat"),
    ];
    let home = home_with(&world, "ha", &tabs);
    let alpha = world.project("alpha");
    let mut a = Spyc::start(&world, &installed, (&home, &alpha), &[], None);
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &["zero", "three", "live"], 0);
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let (socket, own) = the_session(&world, &a);
    came_back(&world, own, 3);
    let _open = go(&world);
    eventually(
        "the session's spyc has seen both programs end",
        || {
            (states_saved_by(&world, own)
                .iter()
                .filter(|s| *s == "ended"))
            .count()
                == 2
        },
        || format!("{:?}", noted_by(&world, own)),
    );
    let before = every_run(&world);
    upgrade::newer_install(&installed);
    let terminal = Terminal::attach(&world, &socket);
    eventually(
        "spyc draws on the attached terminal",
        || terminal.text().contains("alpha-files.txt"),
        || terminal.text(),
    );
    to_files(&terminal.seen, |keys| terminal.type_keys(keys));
    terminal.type_keys(b":upgrade\r");
    upgrade::upgraded_there(&world, &socket, own, &terminal);
    came_back(&world, own, 3);
    assert_eq!(every_run(&world), before, ":upgrade started a tab again");
    no_check_fired(&world, "after the upgrade");
}

/// A program that ends once `^d` has saved the session, the old spyc seeing
/// its exit before the session's jar runs: the save names a program that has
/// gone with its jar, and the new spyc starts none in its place.
#[test]
fn a_tab_that_ends_after_a_ctrl_ds_save_is_not_started_again() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("detach.jar-starting");
    let tabs = [
        waiting(&world, "three", "exit 3"),
        noting(&world, "live", "exec cat"),
    ];
    let mut a = opened(&world, &tabs, &[]);
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &["three", "live"], 0);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b"\x04\x04");
    let gate = detach_window::hold(&fifo, "the ^d stands with its session saved");
    let _open = go(&world);
    eventually(
        "the ended program's jar goes, its exit seen",
        || world.jars().len() == 1,
        || a.tail(),
    );
    drop(gate);
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let (_, own) = the_session(&world, &a);
    came_back(&world, own, 2);
    assert_eq!(runs(&world, "three"), 1, "{:?}", every_run(&world));
    assert_eq!(runs(&world, "live"), 1, "{:?}", every_run(&world));
    no_check_fired(&world, "after the ^d");
}

/// Programs that end while no spyc has them, the old one gone and the new one
/// not yet looking: their jars keep how they ended, and the tabs show it. One
/// that a `SIGTERM` ended is no quit's, so it isn't started again.
#[test]
fn a_tab_that_ends_between_the_two_spycs_shows_its_end() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("app.new");
    let tabs = [
        waiting(&world, "three", "exit 3"),
        waiting(&world, "termed", "kill -TERM $$"),
        noting(&world, "live", "exec cat"),
    ];
    let mut a = opened(&world, &tabs, &[]);
    drop(detach_window::hold(
        &fifo,
        "the first spyc stands at app.new",
    ));
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &["three", "termed", "live"], 0);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b"\x04\x04");
    let gate = detach_window::hold(&fifo, "the session's spyc stands at app.new");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let jars = world.jars();
    let _open = go(&world);
    eventually(
        "two jars keep how their programs ended",
        || {
            jars.iter()
                .filter(|j| described(j, "exit").is_some())
                .count()
                == 2
        },
        || format!("{jars:?}"),
    );
    drop(gate);
    let (socket, own) = the_session(&world, &a);
    came_back(&world, own, 3);
    assert_eq!(runs(&world, "termed"), 1, "{:?}", every_run(&world));
    assert_eq!(runs(&world, "three"), 1, "{:?}", every_run(&world));
    let terminal = Terminal::attach(&world, &socket);
    marked(2, '✕', || terminal.text());
    terminal.type_keys(b"\x011");
    ended_as("exited 3", || terminal.text());
    terminal.type_keys(b"\x012");
    ended_as("ended by signal 15", || terminal.text());
    no_check_fired(&world, "after the ^d");
}

/// How the tabs of a detached project come back to the spyc they left.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// `:attach project`.
    Project,
    /// `:attach tab`.
    Tabs,
}

/// A spyc with two projects, `alpha` and then `kbeta`, which is in view: in
/// each, two tabs whose programs have ended and one that runs.
fn two_projects(world: &World) -> Spyc {
    let tabs = [
        noting(world, "zero", "exit 0"),
        noting(world, "three", "exit 3"),
        noting(world, "live", "exec cat"),
    ];
    let a = opened(world, &tabs, &[]);
    a.wait_drawn("alpha-files.txt");
    started_and_ended(world, a.pid(), &["zero", "three", "live"], 2);
    // The k is for `to_files`: a path typed too soon after `^a k` loses it, and
    // never opens.
    world.project("kbeta");
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b" n\x15../kbeta\r");
    a.wait_drawn("kbeta-files.txt");
    eventually(
        "kbeta's tabs have started and ended too",
        || every_run(world).values().all(|n| *n == 2) && ends_seen(world, a.pid()) >= 4,
        || format!("{:?}", every_run(world)),
    );
    came_back(world, a.pid(), 6);
    a
}

/// A `^d` starts no ended tab again in a project out of view either.
#[test]
fn a_ctrl_d_starts_no_ended_tab_out_of_view() {
    let _turn = Turn::take();
    let world = World::new();
    let mut a = two_projects(&world);
    let before = every_run(&world);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b"\x04\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let (_, own) = the_session(&world, &a);
    came_back(&world, own, 6);
    assert_eq!(every_run(&world), before, "^d started a tab again");
    no_check_fired(&world, "after the ^d");
}

/// A closed project opened again with `Space j` starts the tab whose program
/// the closing ended, once. Those that had ended before that come back ended.
#[test]
fn a_closed_project_opened_again_leaves_its_ended_tabs_ended() {
    let _turn = Turn::take();
    let world = World::new();
    let a = two_projects(&world);
    to_files(&a.seen, |keys| a.type_keys(keys));
    let from = a.seen.lock().unwrap().len();
    let drawn = || starting_tab::drawn_since(&a.seen, from);
    let draws = |what: &str, shows: &str| {
        eventually(what, || drawn().contains(shows), || a.tail());
    };
    a.type_keys(b" x");
    draws("spyc asks before it closes kbeta", "(1running)?");
    let jars = jars_saved_by(&world, a.pid());
    assert_eq!(jars.len(), 6, "every tab's jar is saved: {jars:?}");
    a.type_keys(b"y");
    // Opened again at once, while kbeta's jars may still be ending (#2680).
    a.type_keys(b" j");
    draws("the switcher lists kbeta after alpha, closed", "[2]kbeta");
    a.type_keys(b"2");
    marked(2, '?', || a.text());
    eventually(
        "the tab the closing ended starts again",
        || runs(&world, "live") == 3,
        || format!("{:?}\n{}", every_run(&world), a.tail()),
    );
    came_back(&world, a.pid(), 6);
    let want = [("live", 3), ("three", 2), ("zero", 2)].map(|(name, n)| (name.to_string(), n));
    assert_eq!(every_run(&world), BTreeMap::from(want), "{}", a.tail());
    // A `?` is a detached tab's mark too: the words tell them apart.
    a.type_keys(b"\x011");
    ended_as("exit unknown", || a.text());
    no_check_fired(&world, "after kbeta opened again");
}

/// `:detach project` hands ended tabs over, and an `:attach` takes them back:
/// neither starts one.
fn a_project_moves_with_its_ended_tabs(back: Taken) {
    let _turn = Turn::take();
    let world = World::new();
    let a = two_projects(&world);
    let before = every_run(&world);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b":detach project alpha\r");
    let (socket, own) = the_session(&world, &a);
    came_back(&world, own, 3);
    assert_eq!(every_run(&world), before, ":detach project started a tab");
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let what = if back == Taken::Project {
        "project"
    } else {
        "tab"
    };
    eventually(
        "alpha has left the first spyc",
        || states_saved_by(&world, a.pid()).len() == 3,
        || a.tail(),
    );
    a.type_keys(format!(":attach {what} {name}\r").as_bytes());
    came_back(&world, a.pid(), 6);
    assert_eq!(every_run(&world), before, ":attach {what} started a tab");
    no_check_fired(&world, "after the :attach");
}

#[test]
fn a_detached_project_attached_again_starts_no_ended_tab() {
    a_project_moves_with_its_ended_tabs(Taken::Project);
}

#[test]
fn a_detached_projects_tabs_attached_start_no_ended_tab() {
    a_project_moves_with_its_ended_tabs(Taken::Tabs);
}

/// The spyc a `^d` starts is killed before it restores anything: `spyc -r`
/// of what the `^d` saved finishes the handover, and starts no ended tab.
#[test]
fn a_restore_after_a_handover_died_starts_no_ended_tab() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("app.new");
    let tabs = [
        noting(&world, "zero", "exit 0"),
        noting(&world, "live", "exec cat"),
    ];
    let mut a = opened(&world, &tabs, &[]);
    drop(detach_window::hold(
        &fifo,
        "the first spyc stands at app.new",
    ));
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &["zero", "live"], 1);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b"\x04\x04");
    let gate = detach_window::hold(&fifo, "the session's spyc stands at app.new");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    let (_, own) = the_session(&world, &a);
    let name = session_name(&world);
    let pid = rustix::process::Pid::from_raw(own).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
    eventually("the session's spyc dies", || !alive(own), String::new);
    drop(gate);
    let (r, status, number) = detach_window::spyc_r_row_in(&world, &name, "hr");
    assert!(!status.starts_with("running"), "premise: {status}");
    r.type_keys(&[number]);
    came_back(&world, r.pid(), 2);
    assert_eq!(runs(&world, "zero"), 1, "{:?}", every_run(&world));
    assert_eq!(runs(&world, "live"), 1, "{:?}", every_run(&world));
}

/// `spyc -r` after a quit starts no command that had ended before it: each tab
/// comes back ended, and `^a R` starts the one in view, and only that one.
#[test]
fn a_restore_after_a_quit_leaves_an_ended_tab_ended() {
    let _turn = Turn::take();
    let world = World::new();
    let tabs = [
        noting(&world, "zero", "exit 0"),
        noting(&world, "three", "exit 3"),
    ];
    let mut a = opened(&world, &tabs, &[]);
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &["zero", "three"], 2);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b":q\r");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    let name = world.saved().remove(0).name;
    let (r, _, number) = detach_window::spyc_r_row_in(&world, &name, "hr");
    r.type_keys(&[number]);
    came_back(&world, r.pid(), 2);
    marked(2, '?', || r.text());
    ended_as("exit unknown", || r.text());
    let ran = || every_run(&world).into_values().sum::<usize>();
    assert_eq!(ran(), 2, "{:?}; {}", every_run(&world), r.tail());
    let seen = ends_seen(&world, r.pid());
    r.type_keys(b"\x01R");
    eventually(
        "^a R starts the tab in view, which ends",
        || ran() > 2 && ends_seen(&world, r.pid()) > seen,
        || format!("{:?}\n{}", noted_by(&world, r.pid()), r.tail()),
    );
    came_back(&world, r.pid(), 2);
    assert_eq!(ran(), 3, "{:?}; {}", every_run(&world), r.tail());
}

/// A shell that ended by itself before the quit stays ended beside one program the
/// quit ended, which starts again: each tab is there, and none starts twice.
#[test]
fn a_restore_after_a_quit_leaves_an_ended_shell_ended() {
    let _turn = Turn::take();
    let world = World::new();
    let (tabs, names) = ends_by_itself(&world);
    let rc = world.root.join("shell-rc");
    let vars = [("ENV", rc.to_str().unwrap())];
    let mut a = opened(&world, &tabs, &vars);
    a.wait_drawn("alpha-files.txt");
    started_and_ended(&world, a.pid(), &names, 4);
    to_files(&a.seen, |keys| a.type_keys(keys));
    a.type_keys(b":q\r");
    eventually(
        "spyc asks whether to quit with a program running",
        || squeezed(&a.text()).contains("quitanyway?[y/N]"),
        || a.tail(),
    );
    a.type_keys(b"y");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
    let name = world.saved().remove(0).name;
    let (r, _, number) = detach_window::spyc_r_row_in(&world, &name, "hr");
    r.type_keys(&[number]);
    // Each ended one says so, and the save has the one that runs.
    eventually(
        "the one the quit ended starts again, and no other",
        || {
            runs(&world, "live") == 2
                && states_saved_by(&world, r.pid())
                    == ["ended", "ended", "ended", "ended", "running"]
        },
        || format!("{:?}\n{}", states_saved_by(&world, r.pid()), r.tail()),
    );
    let mut want: BTreeMap<String, usize> = names.map(|n| (n.to_string(), 1)).into();
    want.insert("live".into(), 2);
    assert_eq!(every_run(&world), want, "{}", r.tail());
}
