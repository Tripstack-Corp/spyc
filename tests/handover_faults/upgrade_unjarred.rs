//! A session in its own jar with a tab outside one, opened with
//! `[pane] jars = false`. An upgrade in place replaces spyc, which closes
//! that tab's terminal and ends its program, so `:upgrade` refuses, naming
//! the tab, and so does a yes to `spyc attach`'s offer, which then attaches to
//! the session as it is. A `^d` there only frees the terminal.

use super::closed_pane::{Family, families, gone, notes};
use super::upgrade::newer_install;
use super::*;

/// What the tab outside a jar runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// A program that runs, and ends at its terminal's hangup.
    Running,
    /// One that closed its terminal and runs on: `[exited ?]`. It ends at the
    /// hangup too.
    LetGo,
}

impl Tab {
    /// Its refusal, words run together, as everything drawn is read.
    const fn refusal(self) -> (&'static str, &'static str) {
        match self {
            Self::Running => ("thetab", "runsoutsideajarandwouldend"),
            Self::LetGo => ("closethetab", "first,asitmaystillrunandwouldend"),
        }
    }
}

/// A session in its own jar, a terminal attached by `spyc attach`, and one tab
/// outside a jar.
struct Session {
    installed: PathBuf,
    home: PathBuf,
    project: PathBuf,
    /// The pid of the spyc in the session's jar.
    own: i32,
    terminal: Spyc,
    program: Family,
}

/// `spyc attach` from `installed`.
fn attach(world: &World, installed: &Path, home: &Path, project: &Path) -> Spyc {
    Spyc::start(world, installed, (home, project), &["attach"], None)
}

/// What `terminal` was sent after its first `from` bytes, words run together.
fn since(terminal: &Spyc, from: usize) -> String {
    let seen = terminal.seen.lock().unwrap();
    squeezed(&String::from_utf8_lossy(&seen[from.min(seen.len())..]))
}

/// How many bytes `terminal` was sent.
fn sent(terminal: &Spyc) -> usize {
    terminal.seen.lock().unwrap().len()
}

fn session_with(world: &World, tab: Tab) -> Session {
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let bin = world.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let installed = bin.join("spyc");
    copy_program(env!("CARGO_BIN_EXE_spyc"), &installed).unwrap();
    copy_program(env!("CARGO_BIN_EXE_spyc-jar"), bin.join("spyc-jar")).unwrap();
    // macOS scans a new executable on its first run: not inside the waits.
    let _ = std::process::Command::new(&installed)
        .arg("--version")
        .fork_output();
    let home = world.home("ha", 0);
    std::fs::write(home.join(".spycrc.toml"), "[pane]\njars = false\n").unwrap();
    let project = world.project("alpha");
    let shell = [("SHELL", test_programs::LETS_GO_SHELL)];
    let mut a = Spyc::start_with(world, &installed, (&home, &project), &[], &shell);
    a.wait_drawn("alpha-files.txt");
    a.type_keys(b"\x04");
    assert!(a.exit().success(), "the ^d failed: {}", a.tail());
    eventually(
        "the session's jar runs its spyc",
        || world.sessions().len() == 1 && pid_of(&world.sessions()[0], "program_pid").is_some(),
        || format!("{:?}", world.sessions()),
    );
    let own = answered_pid(&world.sessions()[0], "program_pid");
    let terminal = attach(world, &installed, &home, &project);
    terminal.wait_drawn("alpha-files.txt");
    let command = match tab {
        Tab::Running => format!(
            "sh -c 'echo $$ >> {} || exit 1; exec cat'",
            notes(world).display()
        ),
        Tab::LetGo => test_programs::drops_its_terminal(&world.root, false),
    };
    // `^a c` takes a `%` for the selection.
    let command = command.replace('%', "%%");
    terminal.type_keys(format!("\x01c\x15{command}\r").as_bytes());
    let ended = |l: &String| l.contains("tab ended: ") && l.contains("[exited ?]");
    eventually(
        "the tab's program runs, spyc told of its terminal's close if it closed it",
        || {
            families(world).len() == 1
                && (tab == Tab::Running || noted_by(world, own).iter().any(ended))
        },
        || format!("{:?}\n{}", noted_by(world, own), terminal.tail()),
    );
    assert!(world.jars().is_empty(), "premise: the tab runs in no jar");
    let program = families(world)[0];
    // The keys to the files, off the pane.
    terminal.type_keys(b"\x01k");
    Session {
        installed,
        home,
        project,
        own,
        terminal,
        program,
    }
}

/// How many spycs have started as pid `own`: a second is the upgrade's image.
fn images(world: &World, own: i32) -> usize {
    let started = format!("started, pid {own}");
    (std::fs::read_dir(world.state().join("spyc/events")).into_iter())
        .flatten()
        .flatten()
        .filter_map(|log| std::fs::read_to_string(log.path()).ok())
        .map(|log| log.matches(started.as_str()).count())
        .sum()
}

/// Wait for `terminal` to say, past `from`, what follows `refused`: that the
/// upgrade is refused for `tab`, naming it, its program running on and its
/// spyc the same one.
fn refuses(world: &World, s: &Session, terminal: &Spyc, from: usize, refused: &str, tab: Tab) {
    let mut went = false;
    eventually(
        "spyc answers the upgrade",
        || {
            went = images(world, s.own) > 1 || gone(s.program);
            went || since(terminal, from).contains(tab.refusal().1)
        },
        || format!("{:?}\n{}", noted_by(world, s.own), terminal.tail()),
    );
    if went {
        eventually(
            "the upgrade to end the tab's program",
            || gone(s.program),
            || terminal.tail(),
        );
        panic!(
            "the upgrade went, and ended the tab's program unsaid: {}",
            terminal.tail()
        );
    }
    let said = since(terminal, from);
    let named = format!("{refused}{}", tab.refusal().0);
    assert!(
        said.contains(&named),
        "the refusal doesn't name the tab: {said}"
    );
    assert!(!gone(s.program), "refused, and its program ended: {said}");
    assert_eq!(images(world, s.own), 1, "refused, and spyc was replaced");
    no_check_fired(world, "a refused upgrade");
}

/// `:upgrade`, typed in the session.
fn typed(tab: Tab) {
    let _turn = Turn::take();
    let world = World::new();
    let s = session_with(&world, tab);
    newer_install(&s.installed);
    let from = sent(&s.terminal);
    s.terminal.type_keys(b":upgrade\r");
    refuses(&world, &s, &s.terminal, from, "can'tupgrade:", tab);
}

/// `^d`, which ends nothing, then a yes to the offer of `spyc attach`.
fn attached(tab: Tab) {
    let _turn = Turn::take();
    let world = World::new();
    let mut s = session_with(&world, tab);
    s.terminal.type_keys(b"\x04");
    assert!(
        s.terminal.exit().success(),
        "the ^d failed: {}",
        s.terminal.tail()
    );
    assert!(!gone(s.program), "a ^d in spyc's own jar ended the tab");
    newer_install(&s.installed);
    let terminal = attach(&world, &s.installed, &s.home, &s.project);
    eventually(
        "the offer",
        || terminal.text().contains("Upgrade it? [Y/n]"),
        || terminal.tail(),
    );
    terminal.type_keys(b"y\r");
    refuses(&world, &s, &terminal, 0, "isn'tupgrading:upgrade:", tab);
    assert!(
        terminal.text().contains("; attaching as it is"),
        "{}",
        terminal.tail()
    );
    terminal.wait_drawn("alpha-files.txt");
    assert!(!gone(s.program), "the attach ended the tab's program");
}

#[test]
fn an_upgrade_in_place_is_refused_for_a_tab_outside_a_jar() {
    typed(Tab::Running);
}

#[test]
fn an_upgrade_in_place_is_refused_for_a_program_that_let_go_of_its_terminal() {
    typed(Tab::LetGo);
}

#[test]
fn an_attachs_upgrade_is_refused_for_a_tab_outside_a_jar() {
    attached(Tab::Running);
}

#[test]
fn an_attachs_upgrade_is_refused_for_a_program_that_let_go_of_its_terminal() {
    attached(Tab::LetGo);
}
