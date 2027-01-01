//! What a tab does with the line it was given (#2843): it has the output and
//! the exit code that the line has typed at the shell, in each shell this
//! machine has. As typed is how `:!` runs it: `exec_replace` off.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{PtyHost, PtySpec, stray_tests::spec};
use crate::patience::until;

const SHELLS: [&str; 3] = ["/bin/sh", "/bin/bash", "/bin/zsh"];

/// Lines whose programs are `ok`, which ends with 0, and `no`, which ends
/// with 7: each logs its arguments, `$A` and its directory. `sink` logs what
/// it reads. The rc file has the alias `ll` and the function `fn`.
const LINES: [&str; 47] = [
    "ok a && no b",
    "no a && ok b",
    "no a || ok b",
    "ok a; no b",
    "no a;",
    "ok a & no b; wait",
    "ok a & wait",
    "ok a\nno b",
    "(ok a; no b)",
    "{ ok a; no b; }",
    "if no a; then ok b; else no c; fi",
    "! no a",
    "cd sub && no a",
    "cd sub; no a",
    "cd sub",
    "cd nowhere",
    "A=1 cd sub && no a",
    "\\cd sub && no a",
    "source ./f",
    ". ./f",
    "export A=1; no a",
    "A=1 no a; ok b",
    "ok a | sink",
    "[[ -n x ]] && no a",
    "eval 'ok a; no b'",
    "exec no a",
    "command no a",
    "f() { no a; }; f",
    "ok a >out; no b <out",
    "ok $(ok b; ok c); no d",
    "ok a #x; no y",
    "ok a # it's\nno b # it's",
    "{ok a}",
    "ok a >&2 && no b",
    "echo -e 'a\\tb'",
    "cd sub; ll x",
    "cd sub; fn x",
    "cd sub && bash -c 'no a'",
    "cd sub && bash -c 'no a' \\",
    // One program each.
    "no a \"x && y\"",
    "no a 'x;y'",
    "no a x\\;y",
    "no $(ok b; ok c)",
    "no a >out",
    "no a 2>&1",
    "no a &>out",
    "A=1 no a",
];

/// The programs a line runs, each a script in `bin`. Each line it logs goes
/// to `~/log`.
const PROGRAMS: [(&str, &str); 4] = [
    (
        "ok",
        "echo \"ok <$*> A=$A ${PWD##*/}\" >>\"$HOME/log\" || exit 1\necho \"$*\" || exit 1\n",
    ),
    (
        "no",
        "echo \"no <$*> A=$A ${PWD##*/}\" >>\"$HOME/log\" || exit 1\necho \"$*\" || exit 1\nexit 7\n",
    ),
    ("sink", "echo \"sink <$(cat)>\" >>\"$HOME/log\" || exit 1\n"),
    ("pid", "echo $$ >>\"$HOME/log\" || exit 1\n"),
];

/// Read by `bash` and `zsh`: it notes the pid that read it in `~/rc`.
const RC: &str = "echo $$ >>\"$HOME/rc\"\nalias ll='ok aliased'\nfn() { no \"fn $1\"; }\n";

/// A home with an rc file for each shell, the programs, and a directory with
/// `sub` and the script `f` to run lines in.
struct Home {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
}

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(dir.join("work/sub")).unwrap();
        std::fs::create_dir(dir.join("bin")).unwrap();
        std::fs::write(dir.join("work/f"), "ok sourced\nno $A\n").unwrap();
        for name in [".zshrc", ".bashrc"] {
            std::fs::write(dir.join(name), RC).unwrap();
        }
        // Else Ubuntu's own zshrc asks before the line where zsh's folders are
        // open to all, as on GitHub's: it sets up completion for each zsh.
        std::fs::write(dir.join(".zshenv"), "skip_global_compinit=1\n").unwrap();
        for (name, body) in PROGRAMS {
            crate::fork_lock::write_program(
                dir.join("bin").join(name),
                format!("#!/bin/sh\n{body}"),
            )
            .unwrap();
        }
        Self { _tmp: tmp, dir }
    }

    /// The lines of the file `name`, which is then gone. Those of a command in
    /// the background come in either order, so they are sorted.
    fn taken(&self, name: &str) -> Vec<String> {
        let path = self.dir.join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        let mut lines: Vec<_> = text.lines().map(str::to_string).collect();
        lines.sort();
        lines
    }

    /// `line` run to its end by `shell`, as a tab runs it or `as_typed`.
    fn run(&self, shell: &str, line: &str, as_typed: bool) -> Ran {
        let home = self.dir.display().to_string();
        let env = [
            ("PATH", format!("{home}/bin:/usr/bin:/bin")),
            ("HOME", home.clone()),
            ("ZDOTDIR", home),
            // macOS's `/etc/zshrc` reads one more file for some terminals.
            ("TERM_PROGRAM", String::new()),
        ]
        .map(|(name, value)| (name.to_string(), value));
        let mut host = PtyHost::spawn(PtySpec {
            command: line,
            exec_replace: !as_typed,
            shell: Some(shell),
            project_env: &env,
            cwd: &self.dir.join("work"),
            capture_launch_env: true,
            ..spec()
        })
        .expect("start the line on a PTY");
        let pid = host.process_id().expect("its pid").to_string();
        let (mut screen, mut code) = (String::new(), None);
        until("the line to end", Duration::from_millis(2), || {
            host.drain(|bytes| screen.push_str(&String::from_utf8_lossy(bytes)));
            if host.closed && code.is_none() {
                code = host.child.try_wait().unwrap().map(|end| end.exit_code());
            }
            code.is_some()
        });
        Ran {
            pid,
            code: code.expect("just seen"),
            screen,
            log: self.taken("log"),
            rcs: self.taken("rc"),
        }
    }
}

struct Ran {
    pid: String,
    code: u32,
    screen: String,
    log: Vec<String>,
    /// The pid of each shell that read its rc file.
    rcs: Vec<String>,
}

/// `screen` without what bash 3.2 may say of a `$(…)` where it has job control:
/// it and the child both put the child in its group, and the later one can fail.
/// It says so typed at a shell too, and runs the line all the same. macOS's
/// `/bin/sh` is that bash, by its own name.
fn without_race(screen: &str) -> String {
    let lines = screen.split_inclusive('\n');
    lines
        .filter(|line| !line.contains("sh: child setpgid ("))
        .collect()
}

fn shells() -> impl Iterator<Item = &'static str> {
    SHELLS.into_iter().filter(|s| Path::new(s).exists())
}

/// Whether `shell` has `[[`, `source` and `&>`. dash, the `sh` of Debian and
/// Ubuntu, has none of them.
fn has_bashs_words(home: &Home, shell: &str) -> bool {
    let line = "[[ -n x ]] && source /dev/null && ok a";
    !home.run(shell, line, true).log.is_empty()
}

#[test]
fn a_tab_runs_the_whole_of_its_line() {
    let home = Home::new();
    let mut apart = Vec::new();
    for shell in shells() {
        let bashs_words = has_bashs_words(&home, shell);
        for line in LINES {
            // Put in the background there, and hung up on before it logs.
            if line.contains("&>") && !bashs_words {
                continue;
            }
            let [typed, tab] = [true, false].map(|as_typed| home.run(shell, line, as_typed));
            let runs_none = ["cd sub", "cd nowhere"].contains(&line)
                || line.starts_with("echo")
                || (!bashs_words && (line.starts_with("source") || line.starts_with("[[")));
            // sh reads no rc file, so it has neither the alias nor the function.
            let knows_none = shell == "/bin/sh" && line.ends_with(" x") && line.starts_with("cd");
            // zsh alone reads a group there.
            let bare_brace = shell != "/bin/zsh" && line == "{ok a}";
            assert!(
                runs_none || knows_none || bare_brace || !typed.log.is_empty(),
                "premise: {shell} {line:?} runs a program: {:?}",
                typed.screen
            );
            // A shell says which job it put in the background, by its pid.
            let shown = |ran: &Ran| (!line.contains(" & ")).then(|| without_race(&ran.screen));
            if (typed.code, &typed.log, shown(&typed)) != (tab.code, &tab.log, shown(&tab)) {
                let says = |ran: Ran| (ran.code, ran.log, ran.screen);
                let (typed, tab) = (says(typed), says(tab));
                apart.push(format!(
                    "{shell} {line:?}:\n  typed {typed:?}\n  tab   {tab:?}"
                ));
            }
        }
    }
    assert!(
        apart.is_empty(),
        "{} differ:\n{}",
        apart.len(),
        apart.join("\n")
    );
}

/// A single program takes its shell's place: it has the pid the tab was
/// started with, and its shell read the rc file once.
#[test]
fn a_single_program_takes_its_shells_place() {
    let home = Home::new();
    for shell in shells() {
        for line in [
            "pid",
            "pid;",
            "pid a 'x; y' \"x && y\" x\\;y",
            "A=1 pid $(ok b; ok c) >out",
            "pid a &>out 2>&1",
        ] {
            // Two commands there, the first in the background.
            if line.contains("&>") && !has_bashs_words(&home, shell) {
                continue;
            }
            let ran = home.run(shell, line, false);
            assert!(
                ran.log.contains(&ran.pid),
                "{shell} {line:?} ran as another process than {}: {:?}",
                ran.pid,
                ran.log
            );
            let rcs = usize::from(shell != "/bin/sh");
            assert_eq!(ran.rcs, vec![ran.pid; rcs], "{shell} {line:?}");
        }
    }
}
