//! A checker's measures of what somebody who types ahead gets from a real
//! shell, or a stand-in for an agent, in a tab just opened. They print what
//! happened and judge little: run them with `--nocapture`, on this build and on
//! the one before it.

use super::starting_tab::landed;
use super::*;
use std::time::Instant;

/// What the program in the tab is, and how its shell starts.
struct Shell {
    run: &'static str,
    rc: &'static str,
}

const ZSH: &str = "exec /bin/zsh -i";
const BASH: &str = "exec /bin/bash --rcfile \"$ZDOTDIR/.zshrc\" -i";
const SLOW: &str = "sleep 3\n: > \"$ZDOTDIR/rc-done\"\n";
const ASKS: &str = "printf 'Update? '\nread -k 1 a\nprint -r -- \"$a\" > \"$ZDOTDIR/answer\"\n";
/// An agent by its name: asks a question of its own first, after a moment, and
/// notes each read apart.
const AGENT: &str = "stty raw -echo; sleep 0.8; printf '\\033[?2004h\\033[>1uTrust this folder?'\n\
     exec /usr/bin/perl -e 'open F, \">\", \"$ENV{ZDOTDIR}/reads\"; select F; $| = 1; \
     alarm 60; while (sysread(STDIN, $b, 4096)) { $b =~ s/([^ -~])/sprintf(\"<%02x>\", ord $1)/ge; print F \"$b\\n\" }'";

struct Typist {
    world: World,
    a: Spyc,
    dir: PathBuf,
}

impl Typist {
    fn new(shell: &Shell) -> Self {
        let world = World::new();
        let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
        let (a, _) = plain(&world, spyc, ("ha", "alpha"), Runs::Tabs, None);
        landed(&world, &a, a.pid(), TABS);
        let dir = world.root.join("z");
        std::fs::create_dir(&dir).unwrap();
        crate::fork_lock::write_file(dir.join(".zshrc"), format!("PS1='READY> '\n{}", shell.rc))
            .unwrap();
        // spyc knows a shell by its name.
        let name = match shell.run {
            AGENT => "claude",
            ZSH => "zsh",
            BASH => "bash",
            _ => "zz",
        };
        write_program(
            dir.join(name),
            format!(
                "#!/bin/sh\nexport ZDOTDIR='{d}' HISTFILE=/dev/null\ncd '{d}'\n{}\n",
                shell.run,
                d = dir.display()
            ),
        )
        .unwrap();
        let typist = Self { world, a, dir };
        typist
            .a
            .type_keys(format!("\x01c\x15{}\r", typist.dir.join(name).display()).as_bytes());
        typist
    }

    fn types(&self, keys: &str) {
        self.a.type_keys(keys.as_bytes());
    }

    fn there(&self, name: &str) -> bool {
        self.dir.join(name).exists()
    }

    /// How long until `name` is there, `secs` at the most.
    fn until(&self, name: &str, secs: u64) -> Option<Duration> {
        let from = Instant::now();
        while from.elapsed() < Duration::from_secs(secs) {
            if self.there(name) {
                return Some(from.elapsed());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    fn made(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| !n.starts_with('.') && !["zz", "zsh", "bash", "claude"].contains(&&**n))
            .collect();
        names.sort();
        names
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn held_was_said(&self) -> bool {
        squeezed(&self.a.text()).contains("[inputheld]")
    }

    fn shows(&self) {
        let screen = screen::shown(&self.a.text(), (30, 120));
        for line in screen.lines().filter(|l| !l.trim().is_empty()) {
            println!("    | {}", line.trim_end());
        }
    }
}

const fn sleep(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// A command typed the moment the tab is asked for: when it has run.
#[test]
fn checker_a_first_command() {
    let _turn = Turn::take();
    for (what, run, rc) in [
        ("zsh", ZSH, ""),
        ("zsh, 3 s of startup files", ZSH, SLOW),
        ("bash 3.2", BASH, ""),
        ("bash 3.2, 3 s of startup files", BASH, SLOW),
    ] {
        for round in 0..3 {
            let t = Typist::new(&Shell { run, rc });
            t.types("touch one\r");
            let took = t.until("one", 12);
            println!(
                "FIRST {what} #{round}: ran after {took:?}, held said {}",
                t.held_was_said()
            );
            if round == 0 {
                t.shows();
            }
        }
    }
}

/// A command typed a key each 60 ms from the moment the tab is asked for.
#[test]
fn checker_a_command_typed_in_steps() {
    let _turn = Turn::take();
    for (what, run, rc) in [
        ("zsh", ZSH, ""),
        ("zsh, 3 s of startup files", ZSH, SLOW),
        ("bash 3.2", BASH, ""),
    ] {
        let t = Typist::new(&Shell { run, rc });
        for c in "echo abcdefghijklmnopqrstuvwxyz0123456789 > steps".chars() {
            t.types(&c.to_string());
            std::thread::sleep(sleep(60));
        }
        t.types("\r");
        let took = t.until("steps", 12);
        std::thread::sleep(sleep(100));
        println!(
            "STEPS {what}: ran {took:?} after its Enter, wrote {:?}",
            t.read("steps")
        );
    }
}

/// Two lines pasted at once, or 1.5 s after a first key: none runs by itself,
/// and the chord sends what the shell doesn't ask for.
#[test]
fn checker_lines_pasted() {
    let _turn = Turn::take();
    for (what, run, rc) in [
        ("zsh", ZSH, ""),
        ("zsh, 3 s of startup files", ZSH, SLOW),
        ("bash 3.2", BASH, ""),
    ] {
        for (when, first, wait) in [("at once", "", 0), ("a space, then 1.5 s later", " ", 1500)] {
            let t = Typist::new(&Shell { run, rc });
            t.types(first);
            std::thread::sleep(sleep(wait));
            t.types("\x1b[200~touch p1\ntouch p2\x1b[201~");
            let ran = t.until("p1", 14);
            println!("PASTE {what}, {when}: the first line ran by itself after {ran:?}");
            t.types("\r");
            println!("  after Enter: {:?}, {:?}", t.until("p2", 4), t.made());
            assert_eq!(ran, None, "{what}, {when}: a line ran unasked");
            if !t.there("p1") {
                t.types("\x01>");
                println!("  after ^a >: {:?}, {:?}", t.until("p2", 13), t.made());
            }
            t.shows();
        }
    }
}

/// Shift+Backspace amid a command, as somebody fixing a capital types it.
#[test]
fn checker_a_shifted_backspace() {
    let _turn = Turn::take();
    for (what, run) in [("zsh", ZSH), ("bash 3.2", BASH)] {
        let t = Typist::new(&Shell { run, rc: "" });
        t.types("touch oneX\x1b[127;2u\r");
        println!(
            "SHIFT {what}: ran after {:?}, {:?}",
            t.until("one", 14),
            t.made()
        );
        t.shows();
    }
}

/// One line of 3000 bytes pasted, then Enter.
#[test]
fn checker_a_long_line_pasted() {
    let _turn = Turn::take();
    for (what, run, rc) in [
        ("zsh", ZSH, ""),
        ("zsh, 3 s of startup files", ZSH, SLOW),
        ("bash 3.2", BASH, ""),
    ] {
        let t = Typist::new(&Shell { run, rc });
        t.types(&format!(
            "\x1b[200~echo {} > long\x1b[201~\r",
            "x".repeat(3000)
        ));
        let took = t.until("long", 8);
        std::thread::sleep(sleep(200));
        let wrote = t.read("long").len();
        println!("LONG {what}: ran after {took:?}, wrote {wrote} bytes");
        assert_eq!(wrote, 3001, "{what}: the line was cut, or never ran");
        t.shows();
    }
}

/// A command typed at a shell whose startup files ask something.
#[test]
fn checker_a_question_in_the_startup_files() {
    let _turn = Turn::take();
    let t = Typist::new(&Shell { run: ZSH, rc: ASKS });
    t.types("yes_i_typed\r");
    println!("ASKED: answered after {:?}", t.until("answer", 6));
    std::thread::sleep(sleep(500));
    println!("  it had {:?}", t.read("answer"));
    t.shows();
}

/// `^c` typed early at a shell with slow startup files, then a command.
#[test]
fn checker_an_early_interrupt() {
    let _turn = Turn::take();
    let t = Typist::new(&Shell { run: ZSH, rc: SLOW });
    t.types("touch wrong\x03touch after\r");
    println!(
        "INTERRUPT: ran after {:?}, {:?}",
        t.until("after", 8),
        t.made()
    );
    t.shows();
}

/// Words and Enter typed at an agent that asks something of its own first.
#[test]
fn checker_an_agent_that_asks_first() {
    let _turn = Turn::take();
    let t = Typist::new(&Shell { run: AGENT, rc: "" });
    t.types("fix it\r");
    println!("AGENT: read after {:?}", t.until("reads", 14));
    std::thread::sleep(sleep(1500));
    println!("  a line a read:\n{}", t.read("reads"));
    t.shows();
}

/// `^d` some time after a command typed as the tab opened, or nothing typed.
#[test]
fn checker_a_detach_soon_after() {
    let _turn = Turn::take();
    for (what, run) in [("zsh", ZSH), ("bash 3.2", BASH)] {
        for typed in ["true\r", ""] {
            for wait in [100, 400, 800, 1200, 2000] {
                let mut t = Typist::new(&Shell { run, rc: "" });
                t.types(typed);
                std::thread::sleep(sleep(wait));
                let at = t.a.seen.lock().unwrap().len();
                t.types("\x01k\x04");
                let from = Instant::now();
                let said = loop {
                    let since = super::starting_tab::drawn_since(&t.a.seen, at);
                    if since.contains("mayloseit") || since.contains("maylose") {
                        break "asks";
                    }
                    if t.a.child.try_wait().unwrap().is_some() {
                        break "leaves";
                    }
                    if from.elapsed() > Duration::from_secs(15) {
                        break "neither";
                    }
                    std::thread::sleep(sleep(10));
                };
                println!("DETACH {what}, typed {typed:?}, {wait} ms after: {said}");
            }
        }
    }
}

/// spyc killed while the tab holds a paste of lines, then `spyc -r`: the tab is
/// back, its program the same, and reads only what is typed after.
#[test]
fn checker_a_crash_while_input_is_held() {
    let _turn = Turn::take();
    let mut t = Typist::new(&Shell {
        run: "echo $$ >> starts; stty raw -echo; : > raw; exec cat > got",
        rc: "",
    });
    t.types("\x1b[200~one\ntwo\x1b[201~");
    println!("CRASH: ran after {:?}", t.until("raw", 14));
    std::thread::sleep(sleep(800));
    println!(
        "  held said {}, read by then {:?}",
        t.held_was_said(),
        t.read("got")
    );
    t.a.child.kill().unwrap();
    let _ = t.a.child.wait();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, cwd) = (t.world.root.join("ha"), t.world.root.join("alpha"));
    let b = Spyc::start(&t.world, spyc, (&home, &cwd), &["-r"], None);
    b.wait_drawn("[n]");
    b.type_keys(b"1");
    b.wait_drawn("alpha-files.txt");
    std::thread::sleep(sleep(1500));
    b.type_keys(b"\x01jafter.");
    let from = Instant::now();
    while !t.read("got").ends_with('.') && from.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(sleep(50));
    }
    println!("  read {:?}, starts {:?}", t.read("got"), t.read("starts"));
    t.a = b;
    t.shows();
}
