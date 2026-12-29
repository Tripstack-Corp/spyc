//! A checker's tests of what somebody who types ahead gets from a real shell,
//! or a stand-in for an agent, in a tab just opened. `--nocapture` shows the
//! screens.

use super::starting_tab::landed;
use super::*;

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
        // Ubuntu's `/etc/zsh/zshrc` runs `compinit`, which asks a question of its
        // own where others can write a completion folder, and takes a key for it.
        crate::fork_lock::write_file(dir.join(".zshenv"), "unsetopt global_rcs\n").unwrap();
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

    /// Wait for the program to have made `name`.
    fn makes(&self, name: &str) {
        self.sees(name, || self.there(name));
    }

    fn sees(&self, what: &str, done: impl FnMut() -> bool) {
        eventually(what, done, || {
            format!("{:?}\n{}", self.made(), self.a.tail())
        });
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

    fn shows(&self) {
        let screen = screen::shown(&self.a.text(), (30, 120));
        for line in screen.lines().filter(|l| !l.trim().is_empty()) {
            println!("    | {}", line.trim_end());
        }
    }
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

const SHELLS: [(&str, &str, &str); 4] = [
    ("zsh", ZSH, ""),
    ("zsh, 3 s of startup files", ZSH, SLOW),
    ("bash 3.2", BASH, ""),
    ("bash 3.2, 3 s of startup files", BASH, SLOW),
];

/// A command typed the moment the tab is asked for runs.
#[test]
fn checker_a_first_command() {
    let _turn = Turn::take();
    for (what, run, rc) in SHELLS {
        println!("FIRST {what}");
        let t = Typist::new(&Shell { run, rc });
        t.types("touch one\r");
        t.makes("one");
        t.shows();
    }
}

/// A command typed a key each 60 ms from the moment the tab is asked for is
/// whole.
#[test]
fn checker_a_command_typed_in_steps() {
    let _turn = Turn::take();
    for (what, run, rc) in SHELLS {
        println!("STEPS {what}");
        let t = Typist::new(&Shell { run, rc });
        for c in "echo abcdefghijklmnopqrstuvwxyz0123456789 > steps".chars() {
            t.types(&c.to_string());
            pause(60);
        }
        t.types("\r");
        t.sees("all it wrote", || t.read("steps").ends_with('\n'));
        assert_eq!(t.read("steps"), "abcdefghijklmnopqrstuvwxyz0123456789\n");
    }
}

/// Two lines pasted at once, or 1.5 s after a first key: none runs by itself.
/// Enter runs them at a shell that asks for marks, the chord at one that
/// doesn't.
#[test]
fn checker_lines_pasted() {
    let _turn = Turn::take();
    for (what, run, rc) in SHELLS {
        for (first, wait) in [("", 0), (" ", 1500)] {
            println!("PASTE {what}, after {first:?} and {wait} ms");
            let t = Typist::new(&Shell { run, rc });
            t.types(first);
            pause(wait);
            t.types("\x1b[200~touch p1\ntouch p2\x1b[201~");
            // By the screen: a prompt read in two pieces is drawn in two.
            t.sees("the shell's prompt", || {
                screen::shown(&t.a.text(), (30, 120)).contains("READY>")
            });
            pause(2000);
            assert!(!t.there("p1"), "{what}: a line ran unasked\n{}", t.a.tail());
            t.types(if run == ZSH { "\r" } else { "\x01>\r" });
            t.makes("p2");
            assert!(t.there("p1"), "{what}: the first line was lost");
            t.shows();
        }
    }
}

/// Shift+Backspace amid a command, as somebody fixing a capital types it.
#[test]
fn checker_a_shifted_backspace() {
    let _turn = Turn::take();
    for (what, run) in [("zsh", ZSH), ("bash 3.2", BASH)] {
        println!("SHIFT {what}");
        let t = Typist::new(&Shell { run, rc: "" });
        t.types("touch oneX\x1b[127;2u\r");
        t.makes("one");
        t.shows();
    }
}

/// One line of 3000 bytes pasted, then Enter, is written whole.
#[test]
fn checker_a_long_line_pasted() {
    let _turn = Turn::take();
    for (what, run, rc) in SHELLS {
        println!("LONG {what}");
        let t = Typist::new(&Shell { run, rc });
        let long = "x".repeat(3000);
        t.types(&format!("\x1b[200~echo {long} > long\x1b[201~\r"));
        t.sees("all it wrote", || t.read("long").ends_with('\n'));
        assert_eq!(t.read("long").len(), 3001, "{what}: the line was cut");
    }
}

/// A command typed at a shell whose startup files ask something answers them,
/// as in any terminal.
#[test]
fn checker_a_question_in_the_startup_files() {
    let _turn = Turn::take();
    let t = Typist::new(&Shell { run: ZSH, rc: ASKS });
    t.types("yes_i_typed\r");
    t.sees("an answer", || t.read("answer").ends_with('\n'));
    assert_eq!(t.read("answer"), "y\n");
    t.shows();
}

/// `^c` typed early at a shell with slow startup files drops what was typed
/// before it, and the command after it runs.
#[test]
fn checker_an_early_interrupt() {
    let _turn = Turn::take();
    let t = Typist::new(&Shell { run: ZSH, rc: SLOW });
    t.types("touch wrong\x03touch after\r");
    t.makes("after");
    assert!(!t.there("wrong"), "{:?}", t.made());
    t.shows();
}

/// Words and Enter typed at an agent that asks something of its own first: it
/// reads them once, in order.
#[test]
fn checker_an_agent_that_asks_first() {
    let _turn = Turn::take();
    let t = Typist::new(&Shell { run: AGENT, rc: "" });
    t.types("fix it\r");
    t.sees("the Enter read", || t.read("reads").contains("<0d>"));
    println!("AGENT, a line a read:\n{}", t.read("reads"));
    assert_eq!(t.read("reads").replace('\n', ""), "fix it<0d>");
}

/// `^d` some time after a command typed as the tab opened, or nothing typed:
/// spyc asks or leaves.
#[test]
fn checker_a_detach_soon_after() {
    let _turn = Turn::take();
    for (what, run) in [("zsh", ZSH), ("bash 3.2", BASH)] {
        for typed in ["true\r", ""] {
            for wait in [100, 800, 2000] {
                let mut t = Typist::new(&Shell { run, rc: "" });
                t.types(typed);
                pause(wait);
                let at = t.a.seen.lock().unwrap().len();
                t.types("\x01k\x04");
                let Spyc { seen, child, .. } = &mut t.a;
                let since = || super::starting_tab::drawn_since(seen, at);
                let mut said = "";
                eventually(
                    "spyc asks or leaves",
                    || {
                        if since().contains("maylose") {
                            said = "asks";
                        } else if child.try_wait().unwrap().is_some() {
                            said = "leaves";
                        }
                        !said.is_empty()
                    },
                    since,
                );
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
    t.makes("raw");
    pause(800);
    assert_eq!(t.read("got"), "", "sent before the crash");
    t.a.child.kill().unwrap();
    let _ = t.a.child.wait();
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let (home, cwd) = (t.world.root.join("ha"), t.world.root.join("alpha"));
    let b = Spyc::start(&t.world, spyc, (&home, &cwd), &["-r"], None);
    b.wait_drawn("[n]");
    b.type_keys(b"1");
    b.wait_drawn("alpha-files.txt");
    pause(1500);
    b.type_keys(b"\x01jafter.");
    t.a = b;
    t.sees("what is typed after", || t.read("got").ends_with('.'));
    assert_eq!(t.read("got"), "after.");
    assert_eq!(t.read("starts").lines().count(), 1);
}
