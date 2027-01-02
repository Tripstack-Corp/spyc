//! #2635: a user of macOS's own bash pastes two lines at it. That bash (3.2)
//! never asks for pastes to be marked, so spyc holds the lines, says so, takes
//! nothing typed for an answer and sends them on `^a >` alone. What a program
//! run from it asks for lets nothing in. A zsh asks at each prompt, and what
//! waits for it goes in there, marked.

use std::os::unix::fs::OpenOptionsExt;

use super::*;

/// The size of the terminal a spyc is started in.
const SCREEN: (usize, usize) = (30, 120);

const LINES: &[u8] = b"\x1b[200~echo one >> $RAN\necho two >> $RAN\n\x1b[201~";

/// Programs that leave a terminal's paste marks to whoever comes next, and one
/// that only reads.
const STAND_INS: [(&str, &str); 7] = [
    // A far shell that asks for them, its connection then lost.
    (
        "ssh",
        "printf '\\033[?2004hfar$ '; read x; echo 'reset by peer'; exit 255",
    ),
    // An editor that is killed outright.
    ("killed", "printf '\\033[?2004h'; kill -9 $$"),
    // The same, killed once it is let go: what it asked for was read with it in front.
    (
        "killed_later",
        "printf '\\033[?2004hasks'; read x < $ON; kill -9 $$",
    ),
    // On and off in one write.
    ("blink", "printf '\\033[?2004h\\033[?2004l'"),
    // On, and off again later, with nothing typed between.
    (
        "early",
        "printf '\\033[?2004hstarting'; read x < $GO; printf '\\033[?2004lstarted'; read x < $ON",
    ),
    // Three lines read from the terminal.
    (
        "reads",
        "echo reading; read a; read b; read c; echo \"got-$a-$b-$c\"; read x < $GO",
    ),
    // A job behind the shell, once it is let go.
    ("late", "read x < $ON; printf '\\033[?2004hasked behind'"),
];

/// A spyc whose one tab runs a shell in a home of its own, the pane in focus.
struct Shell {
    a: Spyc,
    world: World,
}

impl Shell {
    fn open(shell: &str, zshrc: &str) -> Self {
        let world = World::new();
        CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
        let home = world.home("ha", 0);
        let tabs = format!("[pane]\ntabs = [{shell:?}]\n");
        std::fs::write(home.join(".spycrc.toml"), tabs).unwrap();
        std::fs::write(home.join(".zshrc"), zshrc).unwrap();
        for fifo in ["go", "on"] {
            let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(world.root.join(fifo))
                .fork_status();
            assert!(made.unwrap().success());
        }
        let bin = world.root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        for (name, body) in STAND_INS {
            write_program(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
        }
        let at = |name: &str| world.root.join(name).display().to_string();
        let vars = [
            ("BIN", at("bin")),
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

    /// Wait for the shell in front to have run what was typed before.
    fn is_back(&self, at: usize) {
        self.a
            .type_keys(format!("echo back-$(({at}+1))\r").as_bytes());
        self.shows(&format!("back-{}", at + 1));
    }

    /// Wait for macOS's bash to be at an empty prompt. What is typed right
    /// behind the key that ends a vim is read by that vim, and lost.
    fn prompts(&self) {
        let empty = |screen: &str| screen.lines().any(|line| line.trim() == "bash-3.2$");
        eventually(
            "bash is at its prompt again",
            || empty(&self.screen()),
            || self.screen(),
        );
    }

    /// Two lines pasted now wait, and go when they are dropped.
    fn holds(&self, when: &str) {
        self.a.type_keys(LINES);
        self.shows("2 lines held");
        assert_eq!(self.file("ran"), "", "a line ran by itself: {when}");
        self.a.type_keys(b"\x01\x7f");
        self.shows("discarded 2 lines");
    }

    /// Let what reads the fifo `name` go on.
    fn lets_go(&self, name: &str) {
        let fifo = self.world.root.join(name);
        std::fs::write(&fifo, "").unwrap();
        // macOS can lose a writer that has gone before a reader asleep in its `open`
        // runs, which then sleeps on: more come until nobody is there.
        let nonblocking = rustix::fs::OFlags::NONBLOCK.bits().cast_signed();
        let mut writer = std::fs::OpenOptions::new();
        writer.write(true).custom_flags(nonblocking);
        eventually(
            &format!("what reads {name} goes on"),
            || writer.open(&fifo).is_err(),
            || self.screen(),
        );
    }

    fn quit(mut self) {
        self.a.type_keys(b"exit\r");
        self.shows("── exited ");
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
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "echo x > $BEGAN\n: < $GO\nPROMPT='P1%# '\n");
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
    let _turn = Turn::take();
    let sh = Shell::open("/bin/bash --norc", "PROMPT='P1%# '\n");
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
        sh.prompts();
        sh.is_back(at);
        sh.holds(runs);
    }
    sh.quit();
}

/// Marks that a program which has gone left on, or had on for a moment, are
/// nobody's: macOS's bash, and what it runs next, would run a marked paste.
#[test]
fn marks_a_gone_program_left_on_let_nothing_into_macoss_bash() {
    let _turn = Turn::take();
    let inner = "/bin/bash --norc";
    for (runs, up, leaves, inside) in [
        ("$BIN/ssh far", "far$", "x\r", false),
        ("$BIN/killed", "Killed: 9", "", false),
        (
            "vim -u NONE new-file; /bin/bash --norc",
            "\"new-file\"",
            "\x1b:q!\r",
            true,
        ),
        ("$BIN/blink; /bin/bash --norc", "bash-3.2$", "", true),
    ] {
        let sh = Shell::open(inner, "");
        sh.shows("bash-3.2$");
        sh.a.type_keys(format!("{runs}\r").as_bytes());
        sh.shows(up);
        sh.a.type_keys(leaves.as_bytes());
        sh.prompts();
        for at in 1..=2 {
            sh.is_back(at);
            sh.holds(runs);
        }
        sh.a.type_keys(b"$BIN/blink\r");
        sh.is_back(3);
        sh.a.type_keys(format!("{inner}\r").as_bytes());
        sh.is_back(4);
        sh.holds("a shell run after marks were on for a moment");
        sh.a.type_keys(b"exit\r");
        sh.a.type_keys(b"$BIN/blink; sh -c 'echo up-$((1+1)); read x < $GO'\r");
        sh.shows("up-2");
        sh.holds("a program run in one line with one that asked");
        sh.lets_go("go");
        if inside {
            sh.a.type_keys(b"exit\r");
        }
        sh.quit();
    }
}

/// A job behind macOS's bash asks for marks: neither the lines that wait nor
/// new ones go in.
#[test]
fn marks_a_job_behind_macoss_bash_asks_for_let_nothing_in() {
    let _turn = Turn::take();
    let sh = Shell::open("/bin/bash --norc", "");
    sh.shows("bash-3.2$");
    sh.a.type_keys(b"$BIN/late &\r");
    sh.is_back(1);
    sh.a.type_keys(LINES);
    sh.shows("2 lines held");
    sh.lets_go("on");
    sh.shows("asked behind");
    sh.shows("2 lines held");
    assert_eq!(sh.file("ran"), "", "a line ran by itself");
    sh.a.type_keys(b"\x01\x7f");
    sh.shows("discarded 2 lines");
    sh.is_back(2);
    sh.holds("after a job behind asked");
    sh.quit();
}

/// A program's own marks, on for its start alone, are seen as its output comes
/// and not only as something is sent: a paste after them waits.
#[test]
fn marks_on_for_a_start_alone_let_nothing_in() {
    let _turn = Turn::take();
    let sh = Shell::open("/bin/bash --norc", "");
    sh.shows("bash-3.2$");
    sh.a.type_keys(b"$BIN/early\r");
    sh.shows("starting");
    sh.lets_go("go");
    sh.shows("started");
    sh.holds("a program whose marks are off by now");
    sh.lets_go("on");
    sh.quit();
}

/// A zsh that is up never meets the hold: not at its prompt, nor in what it
/// runs, before an editor and after.
#[test]
fn a_zsh_that_is_up_never_holds_a_paste() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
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
        sh.a.type_keys(b"$BIN/killed; $BIN/blink; $BIN/killed\r");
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

/// macOS's bash and sh run from a zsh, or in its place, would run a paste
/// though the zsh had asked: it waits, and the zsh's own goes in once it is back.
#[test]
fn macoss_bash_run_from_a_zsh_holds_a_paste() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    for (at, (runs, up)) in [("/bin/bash --norc", "bash-3.2$"), ("sh", "sh-3.2$")]
        .into_iter()
        .enumerate()
    {
        sh.a.type_keys(format!("{runs}\r").as_bytes());
        sh.shows(up);
        sh.is_back(2 * at);
        sh.holds(runs);
        sh.a.type_keys(b"exit\r");
        sh.is_back(2 * at + 1);
        sh.a.type_keys(LINES);
        sh.shows("P1% echo one");
        sh.shows("echo two");
        assert_eq!(sh.file("ran"), "", "a line ran by itself after {runs}");
        sh.a.type_keys(b"\x03clear\r");
        eventually(
            "the screen is clear",
            || !sh.screen().contains("echo two"),
            || sh.screen(),
        );
    }
    sh.a.type_keys(b"exec /bin/bash --norc\r");
    sh.shows("bash-3.2$");
    sh.is_back(4);
    sh.holds("exec bash");
    sh.quit();
}

/// A bash that runs a script or a command isn't at a prompt, and what it runs
/// is in its group: a script that reads gets its paste at once, and so does an
/// editor behind one that asked.
#[test]
fn what_a_macos_bash_was_given_to_run_has_its_paste() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    sh.a.type_keys(b"/bin/bash $BIN/reads\r");
    sh.shows("reading");
    sh.a.type_keys(b"\x1b[200~three\nfour\nfive\n\x1b[201~");
    sh.shows("got-three-four-five");
    sh.lets_go("go");
    sh.is_back(0);
    sh.a.type_keys(b"/bin/bash -c 'vim -u NONE new-file; true'\r");
    sh.shows("\"new-file\"");
    sh.a.type_keys(b"i");
    sh.a.type_keys(LINES);
    sh.shows("echo two");
    assert!(!sh.a.text().contains("lines held"), "{}", sh.screen());
    sh.a.type_keys(b"\x1b:q!\r");
    sh.is_back(1);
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
        "[pane]\ntabs = [\"/bin/bash --norc\"]\n",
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
    shows("── exited ");
    a.type_keys(b"\x01k:q\r");
    assert!(a.exit().success(), "the quit failed: {}", a.tail());
}

/// What the prompt of macOS's bash runs, as `PS1='$(git branch)'` does, is in its
/// group for a moment. Lines pasted just then are for the bash, which would run them.
#[test]
fn macoss_bash_holds_a_paste_while_its_prompt_is_made() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    let made = "PROMPT_COMMAND='x=$(echo made-$((1+1)) >&2; cat $GO)' /bin/bash --norc\r";
    sh.a.type_keys(made.as_bytes());
    sh.shows("made-2");
    sh.holds("a program its prompt runs");
    sh.lets_go("go");
    sh.shows("bash-3.2$");
    sh.a.type_keys(b"exit\r");
    sh.quit();
}

/// A part of a line that macOS's bash runs in a process of its own, with no
/// program started, looks like that bash in all but this. It reads its paste.
#[test]
fn what_reads_in_a_part_of_macoss_bash_has_its_paste() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    sh.a.type_keys(b"/bin/bash --norc\r");
    sh.shows("bash-3.2$");
    for (at, reads) in [
        "(echo up-$((0+1)); read a; read b; echo \"got-$a-$b-1\")",
        "{ echo up-$((1+1)); read a; read b; echo \"got-$a-$b-2\"; } | cat",
    ]
    .into_iter()
    .enumerate()
    {
        sh.a.type_keys(format!("{reads}\r").as_bytes());
        sh.shows(&format!("up-{}", at + 1));
        sh.a.type_keys(b"\x1b[200~three\nfour\n\x1b[201~");
        sh.shows(&format!("got-three-four-{}", at + 1));
        assert!(!sh.a.text().contains("lines held"), "{}", sh.screen());
    }
    sh.a.type_keys(b"exit\r");
    sh.quit();
}

/// `cat` prints nothing as it starts, so its jar hasn't said that it is in front.
#[test]
fn a_silent_program_run_from_macoss_bash_has_its_paste() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    sh.a.type_keys(b"/bin/bash --norc\r");
    sh.shows("bash-3.2$");
    sh.a.type_keys(b"cat > $GOT\r");
    let got = sh.world.root.join("got");
    eventually("cat has its file", || got.exists(), || sh.screen());
    sh.a.type_keys(b"\x1b[200~three\nfour\n\x1b[201~");
    sh.a.type_keys(b"\x04");
    sh.wrote("got", "three\nfour\n");
    assert!(!sh.a.text().contains("lines held"), "{}", sh.screen());
    sh.is_back(0);
    sh.a.type_keys(b"exit\r");
    sh.quit();
}

/// macOS's bash, in its startup file still, has printed nothing, so its jar hasn't
/// said that it is in front of the zsh.
#[test]
fn macoss_bash_holds_a_paste_before_it_has_printed() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    let starts = sh.world.root.join("bin/starts");
    std::fs::write(starts, "echo x > $BEGAN\n: < $GO\n").unwrap();
    sh.shows("P1%");
    sh.a.type_keys(b"/bin/bash --rcfile $BIN/starts\r");
    sh.wrote("began", "x\n");
    sh.holds("a bash that starts");
    sh.lets_go("go");
    sh.shows("bash-3.2$");
    sh.holds("the same at its prompt");
    sh.a.type_keys(b"exit\r");
    sh.quit();
}

/// The program last said to be in front printed, then ended, and the next of its
/// line is macOS's bash, in its startup file still: only the terminal says so.
#[test]
fn macoss_bash_holds_a_paste_with_the_program_before_it_gone() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    let starts = sh.world.root.join("bin/starts");
    std::fs::write(starts, "echo x > $BEGAN\n: < $ON\n").unwrap();
    sh.shows("P1%");
    let line = "sh -c 'echo said-$((1+1)); read x < $GO'; /bin/bash --rcfile $BIN/starts\r";
    sh.a.type_keys(line.as_bytes());
    sh.shows("said-2");
    sh.lets_go("go");
    sh.wrote("began", "x\n");
    sh.holds("a bash that starts behind a program that has gone");
    sh.lets_go("on");
    sh.shows("bash-3.2$");
    sh.a.type_keys(b"exit\r");
    sh.quit();
}

/// Marks that a killed program left on aren't those of what the prompt runs next.
#[test]
fn macoss_bash_holds_a_paste_while_its_prompt_is_made_with_marks_left_on() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    let made = "PROMPT_COMMAND='n=$((n+1)); x=$(echo made-$n >&2; cat $GO)' /bin/bash --norc\r";
    sh.a.type_keys(made.as_bytes());
    sh.shows("made-1");
    sh.lets_go("go");
    sh.shows("bash-3.2$");
    sh.a.type_keys(b"$BIN/killed_later\r");
    sh.shows("asks");
    sh.lets_go("on");
    sh.shows("made-2");
    sh.holds("a program its prompt runs, with marks left on");
    sh.lets_go("go");
    sh.a.type_keys(b"exit\r");
    sh.quit();
}

/// `x=$(fzf)`: what asks there is in the bash's own group, and has its paste.
#[test]
fn what_asked_for_marks_in_macoss_bashs_own_group_has_its_paste() {
    let _turn = Turn::take();
    let sh = Shell::open("zsh", "PROMPT='P1%# '\n");
    sh.shows("P1%");
    sh.a.type_keys(b"/bin/bash --norc\r");
    sh.shows("bash-3.2$");
    // The last `read` takes the mark that ends the paste.
    let asks = "x=$(printf '\\033[?2004hup-'$((1+1)) >&2; read a; read b; read -n 6 c; \
                printf '\\033[?2004l'\"got-$b-1\" >&2)\r";
    sh.a.type_keys(asks.as_bytes());
    sh.shows("up-2");
    sh.a.type_keys(b"\x1b[200~three\nfour\n\x1b[201~");
    sh.shows("got-four-1");
    assert!(!sh.a.text().contains("lines held"), "{}", sh.screen());
    sh.a.type_keys(b"exit\r");
    sh.quit();
}
