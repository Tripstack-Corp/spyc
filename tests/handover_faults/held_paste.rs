//! #2635: a user of macOS's own bash pastes two lines at it. That bash (3.2)
//! never asks for pastes to be marked, so spyc holds the lines, says so, takes
//! nothing typed for an answer and sends them on `^a >` alone. What a program
//! run from it asks for lets nothing in. A zsh asks at each prompt, and what
//! waits for it goes in there, marked.

use super::*;

/// The size of the terminal a spyc is started in.
const SCREEN: (usize, usize) = (30, 120);

const LINES: &[u8] = b"\x1b[200~echo one >> $RAN\necho two >> $RAN\n\x1b[201~";

/// A spyc whose one tab runs a shell in a home of its own, the pane in focus.
struct Shell {
    a: Spyc,
    world: World,
}

impl Shell {
    /// With its tab in a jar or not: without one, spyc itself asks the terminal
    /// who is in front.
    fn open(jars: bool, shell: &str, zshrc: &str) -> Self {
        let world = World::new();
        CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
        let home = world.home("ha", 0);
        let tabs = format!("[pane]\njars = {jars}\ntabs = [{shell:?}]\n");
        std::fs::write(home.join(".spycrc.toml"), tabs).unwrap();
        std::fs::write(home.join(".zshrc"), zshrc).unwrap();
        for fifo in ["go", "on"] {
            let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(world.root.join(fifo))
                .fork_status();
            assert!(made.unwrap().success());
        }
        let at = |name: &str| world.root.join(name).display().to_string();
        let vars = [
            ("RAN", at("ran")),
            ("BEGAN", at("began")),
            ("GO", at("go")),
            ("ON", at("on")),
            ("GOT", at("got")),
            ("EDITOR", "vim -u NONE".to_string()),
            ("ZDOTDIR", home.display().to_string()),
            ("BASH_SILENCE_DEPRECATION_WARNING", "1".to_string()),
        ];
        let vars = vars.each_ref().map(|(k, v)| (*k, v.as_str()));
        let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
        let alpha = world.project("alpha");
        let a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &vars);
        a.wait_drawn("alpha-files.txt");
        a.type_keys(b"\x01j");
        Self { a, world }
    }

    fn screen(&self) -> String {
        screen::shown(&self.a.text(), SCREEN)
    }

    fn shows(&self, needle: &str) {
        eventually(
            &format!("spyc shows {needle:?}"),
            || self.screen().contains(needle),
            || self.screen(),
        );
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.world.root.join(name)).unwrap_or_default()
    }

    /// Wait for the file `name` to hold `text`.
    fn wrote(&self, name: &str, text: &str) {
        eventually(
            &format!("{name} holds {text:?}"),
            || self.file(name) == text,
            || format!("{name}: {:?}\n{}", self.file(name), self.screen()),
        );
    }

    /// Let what reads the fifo `name` go on.
    fn lets_go(&self, name: &str) {
        std::fs::write(self.world.root.join(name), "").unwrap();
    }

    fn quit(mut self) {
        self.a.type_keys(b"exit\r");
        self.shows("[exited");
        self.a.type_keys(b"\x01k:q\r");
        assert!(
            self.a.exit().success(),
            "the quit failed: {}",
            self.a.tail()
        );
    }
}

/// zsh, in its startup file still, has a command typed ahead and two lines
/// pasted behind it. It asks for marks and turns them off for the command, and
/// the lines wait for its next prompt, which they are put on.
#[test]
fn lines_pasted_behind_a_command_typed_ahead_dont_run() {
    pasted_behind_a_command_typed_ahead(true);
}

#[test]
fn lines_pasted_behind_a_command_typed_ahead_dont_run_without_a_jar() {
    pasted_behind_a_command_typed_ahead(false);
}

fn pasted_behind_a_command_typed_ahead(jars: bool) {
    let _turn = Turn::take();
    let sh = Shell::open(jars, "zsh", "echo x > $BEGAN\n: < $GO\nPROMPT='P1%# '\n");
    sh.wrote("began", "x\n");
    sh.a.type_keys(b"echo y > $BEGAN; cat $ON\r");
    sh.a.type_keys(LINES);
    sh.shows("2 lines held: zsh");
    sh.lets_go("go");
    sh.wrote("began", "y\n");
    sh.shows("2 lines held: zsh");
    sh.lets_go("on");
    sh.shows("P1% echo one");
    sh.shows("echo two");
    assert_eq!(sh.file("ran"), "", "a line ran by itself");
    assert!(!sh.screen().contains("held"), "{}", sh.screen());
    sh.a.type_keys(b"\r");
    sh.wrote("ran", "one\ntwo\n");
    sh.quit();
}

/// What macOS's bash runs asks for marks: vim, the editor of `git commit` and
/// a zsh. That bash itself still never did.
#[test]
fn what_macoss_bash_runs_lets_no_later_lines_in() {
    back_in_macoss_bash(true);
}

#[test]
fn what_macoss_bash_runs_lets_no_later_lines_in_without_a_jar() {
    back_in_macoss_bash(false);
}

fn back_in_macoss_bash(jars: bool) {
    let _turn = Turn::take();
    let sh = Shell::open(jars, "/bin/bash --norc", "PROMPT='P1%# '\n");
    sh.shows("bash-3.2$");
    let commit = "git init -q g; git -C g -c user.name=a -c user.email=a@b commit --allow-empty";
    for (at, (runs, up, leaves)) in [
        ("vim -u NONE new-file", "\"new-file\"", "\x1b:q!"),
        (commit, "COMMIT_EDITMSG", "\x1b:q!"),
        ("zsh", "P1%", "exit"),
    ]
    .into_iter()
    .enumerate()
    {
        sh.a.type_keys(format!("{runs}\r").as_bytes());
        sh.shows(up);
        sh.a.type_keys(format!("{leaves}\r").as_bytes());
        sh.a.type_keys(format!("echo back-$(({at}+1))\r").as_bytes());
        sh.shows(&format!("back-{}", at + 1));
        sh.a.type_keys(LINES);
        sh.shows("2 lines held");
        assert_eq!(sh.file("ran"), "", "a line ran by itself after {runs}");
        sh.a.type_keys(b"\x01\x7f");
        sh.shows("dropped 2 lines");
    }
    sh.quit();
}

/// A zsh that is up never meets the hold: not at its prompt, nor in what it
/// runs, before an editor and after.
#[test]
fn a_zsh_that_is_up_never_holds_a_paste() {
    pasted_in_a_zsh_that_is_up(true);
}

#[test]
fn a_zsh_that_is_up_never_holds_a_paste_without_a_jar() {
    pasted_in_a_zsh_that_is_up(false);
}

fn pasted_in_a_zsh_that_is_up(jars: bool) {
    let _turn = Turn::take();
    let sh = Shell::open(jars, "zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    for (at, name) in ["got", "ran"].into_iter().enumerate() {
        let cat = format!("echo {at} > $BEGAN; cat > ${}\r", name.to_uppercase());
        sh.a.type_keys(cat.as_bytes());
        sh.wrote("began", &format!("{at}\n"));
        sh.a.type_keys(b"\x1b[200~three\nfour\n\x1b[201~");
        sh.a.type_keys(b"\x04");
        sh.wrote(name, "three\nfour\n");
        sh.a.type_keys(b"vim -u NONE new-file\r");
        sh.shows("\"new-file\"");
        sh.a.type_keys(b"\x1b:q!\r");
        sh.a.type_keys(format!("rm -f $RAN; echo back-$(({at}+1))\r").as_bytes());
        sh.shows(&format!("back-{}", at + 1));
    }
    sh.a.type_keys(LINES);
    sh.shows("echo two");
    assert_eq!(sh.file("ran"), "", "a line ran by itself");
    assert!(!sh.a.text().contains("held"), "{}", sh.screen());
    sh.a.type_keys(b"\x03");
    sh.quit();
}

#[test]
fn lines_pasted_into_macoss_bash_wait_for_the_chord_alone() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let home = world.home("ha", 0);
    std::fs::write(
        home.join(".spycrc.toml"),
        "[pane]\njars = true\ntabs = [\"/bin/bash --norc\"]\n",
    )
    .unwrap();
    let ran = world.root.join("ran");
    let vars = [
        ("RAN", ran.to_str().unwrap()),
        ("BASH_SILENCE_DEPRECATION_WARNING", "1"),
    ];
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let alpha = world.project("alpha");
    let mut a = Spyc::start_with(&world, spyc, (&home, &alpha), &[], &vars);
    let shows = |needle: &str| {
        let shown = || screen::shown(&a.text(), SCREEN);
        eventually(
            &format!("spyc shows {needle:?}"),
            || shown().contains(needle),
            shown,
        );
    };
    let lines = || std::fs::read_to_string(&ran).unwrap_or_default();
    shows("alpha-files.txt");
    shows("bash-");
    a.type_keys(b"\x01j");
    a.type_keys(LINES);
    shows("2 lines held till bash");
    a.type_keys(b"yes");
    shows("2 lines and 3 keys held");
    assert_eq!(lines(), "", "a key meant for the shell sent the lines");
    a.type_keys(b"\x01>");
    eventually("the lines run", || lines() == "one\ntwo\n", || a.tail());
    shows("sent 2 lines and 3 keys");
    // `yes` is on the prompt still, not run: `^u` clears it.
    a.type_keys(b"\x15echo three >> $RAN\r");
    eventually(
        "a line typed next runs",
        || lines().ends_with("three\n"),
        || a.tail(),
    );
    a.type_keys(b"exit\r");
    shows("[exited");
    a.type_keys(b"\x01k:q\r");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}
